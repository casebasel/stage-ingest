//! Simulation der Scans der PortalCam (Marlon 04.12.2026): Kamera → externe SSD (geprüfte Kopie, `ablauf::sichern`)
//! → fortsetzbarer Upload SSD → NAS (`kaskade::hochladen`) mit Störungen. Wie die Kopier-Simulation gilt: kein Fehler.
//!
//! Zufällige Scans (grosses `.xbin` mit gültigem Aufbau um die Blockgrenzen, kleine Dateien, leere und optionale
//! Ordner, Dateien des Betriebssystems). Gestört wird so:
//! - Abbruch des Uploads an zufälliger Stelle, auch mehrmals (Netz weg, Deckel zu),
//! - halbe Datei auf dem NAS verkürzt, mit gekipptem Byte oder mit Müll am Ende (Verbindung riss mitten im Schreiben),
//! - gekipptes Byte in einer fertig übertragenen Datei auf dem NAS (stille Beschädigung),
//! - SSD-Kopie nach dem Einlesen verändert (dann darf nie freigegeben werden),
//! - SSD-Kopie zwischen zwei Läufen nachgeprüft (neue Generation in ihrer Historie),
//! - Übertragen und Prüfen getrennt wie in der App, mit Beschädigung dazwischen und abgebrochener Prüfung.
//!
//! Geprüft gegen die Wahrheit:
//! 1. Freigabe (2 Kopien) genau dann, wenn SSD und NAS Byte für Byte dem Scan der Kamera gleichen.
//! 2. Vor dem fertigen Upload ist nie etwas freigegeben, und der Stand ist nie „fertig“.
//! 3. Der Upload kommt nach endlich vielen Läufen ohne neue Störung immer an.
//! 4. Die fertige NAS-Kopie besteht ihre ASC-MHL-Historie (mit `ASCMHL_DEBUG` auch die Referenz), die Ampel gleicht
//!    der auf der SSD.
//!
//! `SIM_UPLOAD_ANZAHL` (Standard 40), einzeln `SIM_UPLOAD_NR=<n>`.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;

use ingest_kern::ablauf::{sichern, Ablauf, Meldung};
use ingest_kern::geraet::{Art, Kennung};
use ingest_kern::kaskade::{abschliessen, hochladen, uebertragen, upload_stand, UploadStand};

struct Zufall(u64);

impl Zufall {
    fn neu(saat: u64) -> Self {
        Zufall(saat.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }
    fn zahl(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    fn bis(&mut self, von: u64, bis: u64) -> u64 {
        von + self.zahl() % (bis - von + 1)
    }
    fn ja(&mut self, prozent: u64) -> bool {
        self.bis(0, 99) < prozent
    }
    fn bytes(&mut self, n: usize) -> Vec<u8> {
        let mut v = Vec::with_capacity(n + 8);
        while v.len() < n {
            v.extend_from_slice(&self.zahl().to_le_bytes());
        }
        v.truncate(n);
        v
    }
}

const BLOCK: u64 = ingest_kern::BLOCK as u64;
const TEIL: &str = ingest_kern::TEIL_ENDUNG;

/// `.xbin` mit gültigem Aufbau: Kopf, Nutzdaten, Index (Länge samt Feld), Füllung `0x20` bis zur 4-KiB-Grenze.
fn xbin(z: &mut Zufall) -> Vec<u8> {
    let ziel = match z.bis(0, 5) {
        0 => BLOCK - z.bis(0, 4096),
        1 => BLOCK + z.bis(0, 4096),
        2 => 2 * BLOCK + z.bis(0, BLOCK),
        3 => 3 * BLOCK + z.bis(0, 2 * BLOCK),
        _ => z.bis(5000, BLOCK * 2),
    } as usize;
    let index_laenge = z.bis(4, 5000) as usize;
    let nutz = ziel.saturating_sub(0x20 + index_laenge + 4096).max(1);
    let mut d = Vec::with_capacity(ziel + 8192);
    d.extend_from_slice(b"XBAG\x02\x01\0\0");
    d.extend_from_slice(&1_792_150_820_000_000u64.to_le_bytes());
    d.extend_from_slice(&4519u64.to_le_bytes());
    d.extend_from_slice(&((0x20 + nutz) as u64).to_le_bytes());
    d.extend(z.bytes(nutz));
    d.extend_from_slice(&(index_laenge as u32).to_le_bytes());
    d.extend(z.bytes(index_laenge - 4));
    while d.len() % 4096 != 0 {
        d.push(0x20);
    }
    d
}

/// Ein Scan wie auf der Kamera, unter `<wurzel>/model/<Name>/`. Gibt den Scanordner zurück.
fn scan_erzeugen(z: &mut Zufall, wurzel: &Path) -> PathBuf {
    let name = ["Restaurant", "predigerhof_kreuzung", "Ufer"][z.bis(0, 2) as usize];
    let ordner = wurzel.join("model").join(format!("{name}_2026-10-16-134020"));
    let pd = ordner.join("project_data");
    fs::create_dir_all(pd.join("log")).unwrap();
    fs::create_dir_all(pd.join("model")).unwrap();
    fs::create_dir_all(ordner.join("external_data")).unwrap();
    fs::write(ordner.join("2026-10-16-134020.xbin"), xbin(z)).unwrap();
    let posen = z.bis(3000, 3800);
    let mut csv = String::new();
    for i in 0..posen {
        csv.push_str(&format!("{:.6},1,2,3,0,0,0,1\n", 1_792_150_823.415_673 + i as f64 * 0.1));
    }
    fs::write(pd.join("poses.csv"), csv).unwrap();
    fs::write(pd.join("gnss.csv"), {
        let n = z.bis(0, 3000) as usize;
        z.bytes(n)
    })
    .unwrap();
    fs::write(pd.join("control_points.csv"), if z.ja(30) { z.bytes(157) } else { vec![] }).unwrap();
    fs::write(pd.join("preview_photo.jpg"), {
        let n = z.bis(1, 200_000) as usize;
        z.bytes(n)
    })
    .unwrap();
    fs::write(
        pd.join("log/project.json"),
        format!(r#"{{"DeviceInfo":{{"DeviceModel":"PortalCam"}},"ProjectInfo":{{"ScanTime":{}}}}}"#, posen / 10 + 15),
    )
    .unwrap();
    fs::write(pd.join("log/data.ulg"), {
        let n = z.bis(1, BLOCK + 10) as usize;
        z.bytes(n)
    })
    .unwrap();
    // lixel.zip: leeres, gültiges ZIP (End of Central Directory).
    let mut leer = b"PK\x05\x06".to_vec();
    leer.extend([0u8; 18]);
    fs::write(pd.join("log/lixel.zip"), leer).unwrap();
    fs::write(pd.join("model/metadata.json"), r#"{"points":1000,"version":"2.0"}"#).unwrap();
    fs::write(pd.join("model/octree.bin"), {
        let n = z.bis(1, 300_000) as usize;
        z.bytes(n)
    })
    .unwrap();
    if z.ja(30) {
        let f = pd.join("photo/1_HDE_1");
        fs::create_dir_all(&f).unwrap();
        for c in 0..4 {
            fs::write(f.join(format!("camera_{c}_1792150900000000.jpg")), {
                let n = z.bis(10, 90_000) as usize;
                z.bytes(n)
            })
            .unwrap();
        }
    }
    if z.ja(30) {
        fs::write(ordner.join(".DS_Store"), b"finder").unwrap();
    }
    ordner
}

/// Dateien ohne `ascmhl/` und ohne Dateien des Betriebssystems (Pfad → Inhalt).
fn inhalt(ordner: &Path) -> BTreeMap<String, Vec<u8>> {
    walkdir::WalkDir::new(ordner)
        .min_depth(1)
        .into_iter()
        .filter_entry(|e| {
            !(e.depth() == 1 && e.file_name() == "ascmhl")
                && !ingest_kern::kopie::vom_system(&e.file_name().to_string_lossy())
        })
        .map(Result::unwrap)
        .filter(|e| e.file_type().is_file())
        .map(|e| (e.path().strip_prefix(ordner).unwrap().to_string_lossy().into_owned(), fs::read(e.path()).unwrap()))
        .collect()
}

fn kennung(wert: &str, art: Art) -> Kennung {
    Kennung { wert: wert.into(), sicher: true, art, seriennummer: None, beschreibung: String::new() }
}

fn teile(ordner: &Path) -> Vec<PathBuf> {
    walkdir::WalkDir::new(ordner)
        .into_iter()
        .flatten()
        .filter(|e| e.file_type().is_file() && e.file_name().to_string_lossy().ends_with(TEIL))
        .map(|e| e.into_path())
        .collect()
}

fn ascmhl_referenz(ordner: &Path) -> Result<(), String> {
    let Some(prog) = std::env::var("ASCMHL_DEBUG").ok().filter(|p| !p.is_empty()) else { return Ok(()) };
    let aus = std::process::Command::new(prog).arg("verify").arg(ordner).output().map_err(|e| e.to_string())?;
    if aus.status.success() {
        Ok(())
    } else {
        Err(format!("{}{}", String::from_utf8_lossy(&aus.stdout), String::from_utf8_lossy(&aus.stderr)))
    }
}

fn simulieren(nr: u64) -> Vec<String> {
    let mut z = Zufall::neu(nr);
    let tmp = tempfile::tempdir().unwrap();
    let t = tmp.path();
    let mut fehler: Vec<String> = Vec::new();
    macro_rules! f {
        ($was:expr, $wie:expr) => {
            fehler.push(format!("Sim {nr}: {}: {}", $was, $wie))
        };
    }

    let kamera = scan_erzeugen(&mut z, &t.join("PortalCam"));
    let name = kamera.file_name().unwrap().to_string_lossy().into_owned();
    let wahrheit = inhalt(&kamera);
    let ampel_kamera = ingest_kern::scan::pruefen(&kamera);
    if ampel_kamera.ampel != ingest_kern::scan::Ampel::Gruen {
        f!("Simulierter Scan ist nicht grün", format!("{:?}", ampel_kamera.befunde));
    }

    // 1. Kamera → SSD (eine Kopie, Schwelle 2: nicht freigegeben)
    let ssd = t.join("ssd/HAPPY_END/2026-10-16_PREDIGERHOF/11_SCAN").join(&name);
    let k_ssd = [kennung("platte-ssd", Art::Platte)];
    let a = Ablauf {
        quelle: kamera.clone(),
        schreiben: vec![ssd.clone()],
        vorhandene: vec![],
        fortsetzen: vec![],
        fruehere_historie: vec![],
        kennungen: &k_ssd,
        mit_md5: false,
        zweimal_lesen: false,
        mindest_kopien: 2,
        ganze_karte: true,
        werkzeug: "Stage Ingest".into(),
        version: "sim".into(),
    };
    let g = match sichern(&a, &AtomicBool::new(false), |_| {}) {
        Ok(g) => g,
        Err(e) => {
            f!("Einlesen auf die SSD scheitert", e);
            return fehler;
        }
    };
    if g.freigabe.sicher || g.freigabe.unabhaengige_kopien != 1 {
        f!("Eine Kopie darf nicht freigegeben sein", format!("{:?}", g.freigabe));
    }
    if inhalt(&ssd) != wahrheit {
        f!("SSD-Kopie gleicht dem Scan nicht", String::new());
    }

    // SSD nachträglich verändert: Der Upload darf nie freigeben.
    let ssd_verfaelscht = z.ja(10);
    if ssd_verfaelscht {
        let p = ssd.join("2026-10-16-134020.xbin");
        let mut d = fs::read(&p).unwrap();
        let i = z.bis(0x20, d.len() as u64 - 1) as usize;
        d[i] ^= 1 << z.bis(0, 7);
        fs::write(&p, d).unwrap();
    }

    // 2. SSD → NAS, fortsetzbar, mit Störungen
    let nas = t.join("nas/HAPPY_END/2026-10-16_PREDIGERHOF/11_SCAN").join(&name);
    let kennungen = [kennung("platte-ssd", Art::Platte), kennung("nas", Art::Netz)];
    let stoerungen = z.bis(0, 5);
    let mut laeufe = 0;
    let mut freigegeben = false;
    loop {
        laeufe += 1;
        if laeufe > stoerungen + 4 {
            f!("Upload kommt nicht an", format!("{laeufe} Läufe, Stand {:?}", upload_stand(&ssd, &nas)));
            break;
        }
        let stoeren = laeufe <= stoerungen;
        // Abbruch an zufälliger Stelle (Netz weg).
        let abbruch = Arc::new(AtomicBool::new(false));
        let grenze = if stoeren && z.ja(70) {
            Some(z.bis(1, wahrheit.values().map(|d| d.len() as u64).sum::<u64>().max(2)))
        } else {
            None
        };
        let a2 = Arc::clone(&abbruch);
        let melder = move |m: Meldung| {
            if let (Meldung::Kopieren(ingest_kern::kopie::Meldung::Bytes { gelesen }), Some(g)) = (&m, grenze) {
                if *gelesen >= g {
                    a2.store(true, Ordering::SeqCst);
                }
            }
        };
        // Wie in der App: Übertragen und Prüfen getrennt (der nächste Scan lädt, während dieser geprüft wird), mit
        // Beschädigung dazwischen und einer abgebrochenen Prüfung, die mit derselben Übertragung wiederholt wird.
        let r = if !z.ja(50) {
            hochladen(&ssd, &nas, &kennungen, 2, "Stage Ingest", "sim", &abbruch, melder)
        } else {
            match uebertragen(&ssd, &nas, &kennungen, &abbruch, melder) {
                Err(e) => Err(e),
                Ok(k) => {
                    if stoeren && z.ja(30) {
                        let fertige: Vec<String> =
                            inhalt(&nas).into_iter().filter(|(_, d)| !d.is_empty()).map(|(p, _)| p).collect();
                        if !fertige.is_empty() {
                            let p = nas.join(&fertige[z.bis(0, fertige.len() as u64 - 1) as usize]);
                            let mut d = fs::read(&p).unwrap();
                            let i = z.bis(0, d.len() as u64 - 1) as usize;
                            d[i] ^= 0x04;
                            fs::write(&p, d).unwrap();
                        }
                    }
                    if stoeren && z.ja(30) {
                        let ab = AtomicBool::new(true);
                        if abschliessen(&ssd, &nas, &k, &kennungen, 2, "Stage Ingest", "sim", &ab, None, |_| {}).is_ok()
                        {
                            f!("Abgebrochene Prüfung gilt als erledigt", String::new());
                        }
                        if upload_stand(&ssd, &nas) == UploadStand::Fertig {
                            f!("Nach abgebrochener Prüfung gilt der Upload als fertig", String::new());
                        }
                    }
                    let g = AtomicU64::new(0);
                    let r = abschliessen(
                        &ssd,
                        &nas,
                        &k,
                        &kennungen,
                        2,
                        "Stage Ingest",
                        "sim",
                        &AtomicBool::new(false),
                        Some(&g),
                        |_| {},
                    );
                    if r.is_ok() && g.load(Ordering::SeqCst) == 0 && !wahrheit.values().all(|d| d.is_empty()) {
                        f!("Fortschritt beim Prüfen zählt keine Bytes", String::new());
                    }
                    r
                }
            }
        };
        match r {
            Err(e) => {
                if grenze.is_none() && !abbruch.load(Ordering::SeqCst) {
                    f!("Upload ohne Störung scheitert", e);
                    break;
                }
                if upload_stand(&ssd, &nas) == UploadStand::Fertig {
                    f!("Nach einem Abbruch gilt der Upload als fertig", String::new());
                }
            }
            Ok(h) => {
                let nas_gleich = inhalt(&nas) == wahrheit;
                let ssd_gleich = inhalt(&ssd) == wahrheit;
                if h.freigabe.sicher && !(nas_gleich && ssd_gleich) {
                    f!(
                        "Freigegeben, obwohl eine Kopie nicht dem Scan gleicht",
                        format!("NAS {nas_gleich}, SSD {ssd_gleich}")
                    );
                }
                if h.freigabe.sicher {
                    freigegeben = true;
                    if upload_stand(&ssd, &nas) != UploadStand::Fertig {
                        f!("Freigegeben, aber Stand nicht fertig", format!("{:?}", upload_stand(&ssd, &nas)));
                    }
                    if !teile(&nas).is_empty() {
                        f!("Halbe Dateien nach dem fertigen Upload", format!("{:?}", teile(&nas)));
                    }
                    break;
                }
                if ssd_verfaelscht {
                    // Richtig: nie freigegeben. Ein weiterer Lauf ändert daran nichts.
                    if h.urteile[0].gut() {
                        f!("Verfälschte SSD-Kopie gilt als gut", String::new());
                    }
                    break;
                }
                if upload_stand(&ssd, &nas) == UploadStand::Fertig {
                    f!("Nicht freigegeben, aber Stand fertig", format!("{:?}", h.freigabe.grund));
                }
                if h.entfernt.is_empty() && h.urteile[1].gut() {
                    f!("Gute Kopie ohne Freigabe", h.freigabe.grund.clone());
                    break;
                }
            }
        }
        if !stoeren {
            continue;
        }
        // Zwischen zwei Läufen: was eine abgerissene Verbindung hinterlassen kann.
        let halbe = teile(&nas);
        if let Some(p) = halbe.first() {
            let mut d = fs::read(p).unwrap();
            match z.bis(0, 3) {
                0 if !d.is_empty() => d.truncate(z.bis(0, d.len() as u64 - 1) as usize),
                1 if !d.is_empty() => {
                    let i = z.bis(0, d.len() as u64 - 1) as usize;
                    d[i] ^= 1;
                }
                2 => {
                    let n = z.bis(1, BLOCK * 2) as usize;
                    d.extend(z.bytes(n));
                }
                _ => {}
            }
            fs::write(p, d).unwrap();
        }
        if z.ja(15) && !ssd_verfaelscht {
            // Die SSD-Kopie wird zwischendurch nachgeprüft (z. B. Scan nochmals eingelesen): neue Generation in-place.
            let k = ingest_kern::kopie::kopieren(
                &ingest_kern::kopie::Auftrag {
                    quelle: ssd.clone(),
                    vorhandene: vec![ssd.clone()],
                    ..Default::default()
                },
                &AtomicBool::new(false),
                |_| {},
            )
            .unwrap();
            let angaben = ingest_kern::mhl::Angaben {
                werkzeug: "Stage Ingest".into(),
                version: "sim".into(),
                zeit: chrono::Utc::now() + chrono::TimeDelta::seconds(laeufe as i64),
                nur_pruefen: true,
            };
            ingest_kern::mhl::schreiben(&ssd, &k, &angaben).unwrap();
        }
        if z.ja(20) {
            // Stille Beschädigung einer schon übertragenen Datei.
            let fertige: Vec<String> =
                inhalt(&nas).into_iter().filter(|(_, d)| !d.is_empty()).map(|(p, _)| p).collect();
            if !fertige.is_empty() {
                let p = nas.join(&fertige[z.bis(0, fertige.len() as u64 - 1) as usize]);
                let mut d = fs::read(&p).unwrap();
                let i = z.bis(0, d.len() as u64 - 1) as usize;
                d[i] ^= 0x10;
                fs::write(&p, d).unwrap();
            }
        }
    }

    if ssd_verfaelscht {
        if freigegeben {
            f!("Verfälschte SSD-Kopie wurde freigegeben", String::new());
        }
        return fehler;
    }
    if !freigegeben {
        return fehler;
    }
    match ingest_kern::mhl::nachpruefen(&nas, &AtomicBool::new(false), |_| {}) {
        Ok(n) if n.gut() => {}
        Ok(n) => f!("NAS-Kopie besteht ihre Historie nicht", format!("{:?}", n.abweichungen)),
        Err(e) => f!("Historie der NAS-Kopie nicht lesbar", e.to_string()),
    }
    if let Err(e) = ascmhl_referenz(&nas) {
        f!("ascmhl verify der NAS-Kopie (Referenz)", e);
    }
    if ingest_kern::scan::pruefen(&nas).ampel != ampel_kamera.ampel {
        f!("Ampel der NAS-Kopie weicht ab", format!("{:?}", ingest_kern::scan::pruefen(&nas).befunde));
    }
    // Nochmals hochladen geht nicht: fertig.
    if hochladen(&ssd, &nas, &kennungen, 2, "t", "sim", &AtomicBool::new(false), |_| {}).is_ok() {
        f!("Fertiger Upload lässt sich nochmals beschreiben", String::new());
    }
    fehler
}

#[test]
fn scans_hochladen_ohne_fehler() {
    let anzahl: u64 = std::env::var("SIM_UPLOAD_ANZAHL").ok().and_then(|n| n.parse().ok()).unwrap_or(40);
    let einzeln: Option<u64> = std::env::var("SIM_UPLOAD_NR").ok().and_then(|n| n.parse().ok());
    let mut alle = Vec::new();
    for nr in einzeln.map_or(1..=anzahl, |n| n..=n) {
        alle.extend(simulieren(nr));
    }
    for f in alle.iter().take(30) {
        println!("FEHLER {f}");
    }
    assert!(alle.is_empty(), "{} Fehler in der Upload-Simulation, siehe oben", alle.len());
}
