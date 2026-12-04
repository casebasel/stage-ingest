//! Kopie aus Kopie („Kaskade“, Silverstack „Backup“, Hedge „Cascading Copies“): Ist die Karte nicht mehr da, wird die
//! fehlende Kopie aus einer früheren, geprüften Kopie erstellt (Marlon, 08.10.2026).
//!
//! Gültig ist sie nur, wenn sie gegen die **ursprünglichen Prüfsummen der Karte** geprüft wird, nicht gegen eine neue
//! Lesung der ersten Kopie (Recherche 08.10.2026, ASC MHL 5.3.1 und 5.6). Darum:
//! 1. Die Quelle muss eine Kopie mit ASC-MHL-Historie sein; ihr `ascmhl`-Ordner wird mitkopiert (die Kette bleibt).
//! 2. Jede Datei der Quelle muss in der Historie eine frühere Prüfsumme haben und dazu passen. Fehlt eine oder weicht
//!    sie ab, ist die Quelle nicht mehr die Karte; dann zählt weder sie noch die neue Kopie.
//! 3. Die neue Kopie wird wie jede andere ohne Cache zurückgelesen; die neue MHL-Generation (`transfer`) trägt
//!    `verified` gegen die übernommene Historie.

use std::path::Path;
use std::sync::atomic::AtomicBool;

use crate::kopie::{kopieren, Auftrag, Kopie, Meldung};
use crate::pruefen::Abweichung;

pub struct Kaskade {
    pub kopie: Kopie,
    /// Abweichungen der Quelle gegenüber den ursprünglichen Prüfsummen (leer = Quelle entspricht der Karte).
    pub quelle_abweichungen: Vec<Abweichung>,
}

/// Kopiert `quelle` (eine geprüfte Kopie mit `ascmhl/`) nach `ziel` (muss neu sein) und gleicht sie mit der Historie ab.
pub fn aus_kopie(
    quelle: &Path,
    ziel: &Path,
    abbruch: &AtomicBool,
    melden: impl FnMut(Meldung),
) -> Result<Kaskade, String> {
    if !quelle.join(crate::mhl::ORDNER).is_dir() {
        return Err(format!(
            "{} hat kein ASC MHL: Eine Kopie ohne Prüfsummen der Karte kann nicht als Quelle dienen.",
            quelle.display()
        ));
    }
    match crate::zielstand::bestimmen(quelle, ziel) {
        crate::zielstand::Stand::Neu => {}
        crate::zielstand::Stand::Vorhanden { .. } => {
            return Err(format!("{} enthält diese Kopie schon vollständig.", ziel.display()))
        }
        crate::zielstand::Stand::Unterbrochen { vorhanden, gesamt } => {
            return Err(format!(
            "{} enthält eine unterbrochene Kopie ({vorhanden} von {gesamt} Dateien). Bitte ein anderes Ziel wählen.",
            ziel.display()
        ))
        }
        crate::zielstand::Stand::Ergaenzen { .. } => {
            return Err(format!(
                "{} enthält eine frühere Kopie, der neue Dateien fehlen. Bitte ein anderes Ziel wählen.",
                ziel.display()
            ))
        }
        crate::zielstand::Stand::Abweichend { grund } => {
            return Err(format!("{} existiert schon ({grund}). Bitte ein anderes Ziel wählen.", ziel.display()))
        }
    }
    // MD5 immer mitrechnen: die Historie kann MD5 enthalten, dann wird auch dagegen geprüft.
    let auftrag = Auftrag { quelle: quelle.into(), ziele: vec![ziel.into()], mit_md5: true, ..Default::default() };
    let kopie = kopieren(&auftrag, abbruch, melden).map_err(|e| e.to_string())?;
    let mut abw =
        crate::mhl::historie_abgleichen(&kopie).map_err(|e| format!("ASC MHL der Quelle nicht lesbar: {e}"))?;
    abw.extend(
        crate::mhl::ohne_historie(&kopie)
            .map_err(|e| format!("ASC MHL der Quelle nicht lesbar: {e}"))?
            .into_iter()
            .map(|pfad| Abweichung::Unlesbar { pfad, fehler: "ohne frühere Prüfsumme der Karte".into() }),
    );
    Ok(Kaskade { kopie, quelle_abweichungen: abw })
}

/// Zustand eines Ziels für die fortsetzbare Kopie aus Kopie (Upload einer Kopie aufs NAS, z. B. Scans der PortalCam
/// von der externen SSD; Marlon 04.12.2026). Verglichen werden alle Dateien der Quelle samt ihrer `ascmhl/`.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[serde(tag = "art", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum UploadStand {
    Neu,
    /// Alles im Ziel stammt von der Quelle (gleiche Namen, keine grössere Datei), es fehlt noch etwas oder die
    /// Prüfung kam nie zum Ende.
    Unterbrochen {
        vorhanden: usize,
        gesamt: usize,
        bytes_vorhanden: u64,
        bytes_gesamt: u64,
    },
    /// Vollständig hochgeladen und geprüft: die Historie im Ziel hat eine Generation mehr als die Quelle.
    Fertig,
    Abweichend {
        grund: String,
    },
}

/// Bestimmt den [`UploadStand`] von `ziel` für die Kopie `quelle`.
pub fn upload_stand(quelle: &Path, ziel: &Path) -> UploadStand {
    use crate::kopie::vom_system;
    if !ziel.exists()
        || std::fs::read_dir(ziel)
            .map(|mut d| d.all(|e| e.is_ok_and(|e| vom_system(&e.file_name().to_string_lossy()))))
            .unwrap_or(false)
    {
        return UploadStand::Neu;
    }
    let soll = match crate::kopie::ueberblick_dateien(quelle) {
        Ok(d) => d,
        Err(e) => return UploadStand::Abweichend { grund: format!("Quelle nicht lesbar: {e}") },
    };
    let mut da = std::collections::BTreeMap::new();
    let mut teile = std::collections::BTreeMap::new();
    for e in walkdir::WalkDir::new(ziel)
        .min_depth(1)
        .into_iter()
        .filter_entry(|e| !vom_system(&e.file_name().to_string_lossy()))
    {
        let Ok(e) = e else { return UploadStand::Abweichend { grund: "Ziel nicht vollständig lesbar".into() } };
        if !e.file_type().is_file() {
            continue;
        }
        let rel = crate::kopie::relativ(ziel, e.path());
        let groesse = e.metadata().map(|m| m.len()).unwrap_or(0);
        match rel.strip_suffix(&format!(".{}", crate::TEIL_ENDUNG)) {
            Some(r) => {
                teile.insert(r.to_owned(), groesse);
            }
            None => {
                da.insert(rel, groesse);
            }
        }
    }
    let daten = |m: &std::collections::BTreeMap<String, u64>| -> std::collections::BTreeMap<String, u64> {
        m.iter().filter(|(p, _)| !p.starts_with("ascmhl/")).map(|(p, g)| (p.clone(), *g)).collect()
    };
    // Fertig: alle Dateien gleich, keine halbe, und das Ziel trägt eine eigene, geprüfte Generation.
    if teile.is_empty() && daten(&soll) == daten(&da) && eigene_generation_belegt(quelle, ziel) {
        return UploadStand::Fertig;
    }
    // Die mitkopierte `ascmhl/` eines unfertigen Ziels ist nur Übertragung, keine eigene Historie: Hat die Quelle
    // seither eine Generation mehr (z. B. nochmals von der Kamera nachgeprüft), überträgt das Fortsetzen sie neu.
    let historie = |p: &str| p.starts_with("ascmhl/");
    let fremd: Vec<&String> =
        da.keys().chain(teile.keys()).filter(|p| !historie(p) && !soll.contains_key(*p)).collect();
    let anders: Vec<&String> =
        da.iter().filter(|(p, g)| !historie(p) && soll.get(*p).is_some_and(|s| s != *g)).map(|(p, _)| p).collect();
    // Eine halbe Datei, die grösser ist als die Quelle, kann nur Müll am Ende tragen: Das Fortsetzen verwirft sie.
    if fremd.is_empty() && anders.is_empty() {
        let bytes_gesamt = soll.values().sum();
        let bytes_vorhanden = da.values().sum::<u64>()
            + teile.iter().map(|(p, g)| (*g).min(soll.get(p).copied().unwrap_or(0))).sum::<u64>();
        return UploadStand::Unterbrochen { vorhanden: da.len(), gesamt: soll.len(), bytes_vorhanden, bytes_gesamt };
    }
    let mut teile_text = Vec::new();
    if !fremd.is_empty() {
        teile_text.push(format!("{} Dateien, die nicht zu dieser Kopie gehören (z. B. {})", fremd.len(), fremd[0]));
    }
    if !anders.is_empty() {
        teile_text.push(format!("{} Dateien mit anderer Grösse (z. B. {})", anders.len(), anders[0]));
    }
    UploadStand::Abweichend { grund: teile_text.join(", ") }
}

/// Trägt `ziel` eine eigene Generation (`transfer`, nicht aus der Quelle mitkopiert), die jede Datei mit der Prüfsumme
/// der Kamera führt (erste Generation der Quelle)? Die schreibt [`hochladen`] erst nach dem vollständigen Zurücklesen.
/// Eine beschädigte oder halb übertragene `.mhl` besteht das nicht.
fn eigene_generation_belegt(quelle: &Path, ziel: &Path) -> bool {
    let (Ok(q), Ok(z)) = (crate::mhl::generationen_lesen(quelle), crate::mhl::generationen_lesen(ziel)) else {
        return false;
    };
    let Some((_, kamera)) = q.first() else { return false };
    let namen: std::collections::BTreeSet<&str> = q.iter().map(|(g, _)| g.datei.as_str()).collect();
    let soll: std::collections::BTreeMap<&str, &str> = kamera
        .iter()
        .filter(|d| !d.pfad.starts_with("ascmhl/"))
        .filter_map(|d| Some((d.pfad.as_str(), d.xxh128.as_deref()?)))
        .collect();
    !soll.is_empty()
        && z.iter().any(|(g, eintraege)| {
            let ist: std::collections::BTreeMap<&str, &str> =
                eintraege.iter().filter_map(|d| Some((d.pfad.as_str(), d.xxh128.as_deref()?))).collect();
            !namen.contains(g.datei.as_str())
                && g.prozess == "transfer"
                && soll.iter().all(|(p, h)| ist.get(p) == Some(h))
        })
}

/// Wie [`aus_kopie`], aber fortsetzbar (Upload übers Netz): Das Ziel darf neu oder unterbrochen sein
/// ([`upload_stand`]); nach einem Abbruch oder Netzfehler bleibt alles Geschriebene stehen, auch halbe Dateien, und
/// der nächste Lauf setzt dort fort. Gelesen, gerechnet und gegen die Historie geprüft wird trotzdem alles; das
/// Zurücklesen ohne Cache (beim Aufrufer) prüft jedes Byte des Ziels.
pub fn aus_kopie_fortsetzbar(
    quelle: &Path,
    ziel: &Path,
    abbruch: &AtomicBool,
    melden: impl FnMut(Meldung),
) -> Result<Kaskade, String> {
    if !quelle.join(crate::mhl::ORDNER).is_dir() {
        return Err(format!(
            "{} hat kein ASC MHL: Eine Kopie ohne Prüfsummen der Kamera kann nicht als Quelle dienen.",
            quelle.display()
        ));
    }
    match upload_stand(quelle, ziel) {
        UploadStand::Neu | UploadStand::Unterbrochen { .. } => {
            // Ein unfertiges Ziel hat keine eigene Historie (sonst wäre es fertig): seine `ascmhl/` ist eine
            // ungeprüfte Teilkopie der Quelle und wird neu übertragen (klein), damit sie sicher der Quelle gleicht.
            let h = ziel.join(crate::mhl::ORDNER);
            if h.is_dir() {
                std::fs::remove_dir_all(&h).map_err(|e| format!("{}: {e}", h.display()))?;
            }
        }
        UploadStand::Fertig => {
            return Err(format!("{} ist schon vollständig hochgeladen und geprüft.", ziel.display()))
        }
        UploadStand::Abweichend { grund } => {
            return Err(format!("{} existiert schon und passt nicht zu dieser Kopie ({grund}).", ziel.display()))
        }
    }
    let auftrag = Auftrag {
        quelle: quelle.into(),
        ziele: vec![ziel.into()],
        mit_md5: true,
        fortsetzen: vec![ziel.into()],
        teile_fortsetzen: true,
        ..Default::default()
    };
    let kopie = kopieren(&auftrag, abbruch, melden).map_err(|e| e.to_string())?;
    let mut abw =
        crate::mhl::historie_abgleichen(&kopie).map_err(|e| format!("ASC MHL der Quelle nicht lesbar: {e}"))?;
    abw.extend(
        crate::mhl::ohne_historie(&kopie)
            .map_err(|e| format!("ASC MHL der Quelle nicht lesbar: {e}"))?
            .into_iter()
            .map(|pfad| Abweichung::Unlesbar { pfad, fehler: "ohne frühere Prüfsumme der Kamera".into() }),
    );
    Ok(Kaskade { kopie, quelle_abweichungen: abw })
}

/// Nach einem Zurücklesen mit Abweichungen: Dateien des Ziels, deren Inhalt nicht stimmt, entfernen, damit der nächste
/// Upload nur sie neu überträgt (sonst bliebe eine gleich grosse, falsche Datei für immer stehen). Nur für ein noch
/// nie geprüftes Upload-Ziel (keine neue Generation), nie für eine gezählte Kopie. Gibt die entfernten Pfade zurück.
pub fn falsche_entfernen(ziel: &Path, abweichungen: &[Abweichung]) -> Vec<String> {
    let mut weg = Vec::new();
    for a in abweichungen {
        let pfad = match a {
            Abweichung::Pruefsumme { pfad, .. }
            | Abweichung::Groesse { pfad, .. }
            | Abweichung::Unlesbar { pfad, .. } => pfad,
            Abweichung::Zusaetzlich { pfad } if pfad.ends_with(crate::TEIL_ENDUNG) => pfad,
            _ => continue,
        };
        if std::fs::remove_file(ziel.join(pfad)).is_ok() {
            weg.push(pfad.clone());
        }
    }
    if !weg.is_empty() {
        let _ = crate::ohne_cache::ordner_sichern(ziel);
    }
    weg
}

/// Ergebnis von [`hochladen`].
#[derive(Debug, Clone)]
pub struct Hochgeladen {
    pub kopie: crate::kopie::Kopie,
    /// Quelle zuerst, dann das Ziel.
    pub urteile: Vec<crate::pruefen::Urteil>,
    pub freigabe: crate::freigabe::Freigabe,
    /// Dateien des Ziels, die beim Zurücklesen nicht stimmten und entfernt wurden: der nächste Lauf überträgt sie neu.
    pub entfernt: Vec<String>,
}

/// Der ganze fortsetzbare Upload einer geprüften Kopie (`quelle`, mit ASC MHL) nach `ziel` (z. B. NAS über ZeroTier),
/// getestet in `tests/simulation_upload.rs`: [`uebertragen`], dann [`abschliessen`]. Die App lässt beide Schritte
/// verschiedener Scans gleichzeitig laufen (Marlon 04.12.2026: der nächste Upload beginnt, während der vorige auf
/// dem NAS geprüft wird); hier nacheinander.
///
/// `Err` bei Abbruch oder Fehler vor dem Urteil: dann bleibt alles Geschriebene für das Fortsetzen stehen.
#[allow(clippy::too_many_arguments)]
pub fn hochladen(
    quelle: &Path,
    ziel: &Path,
    kennungen: &[crate::geraet::Kennung; 2],
    mindest_kopien: usize,
    werkzeug: &str,
    version: &str,
    abbruch: &AtomicBool,
    mut melden: impl FnMut(crate::ablauf::Meldung),
) -> Result<Hochgeladen, String> {
    let k = uebertragen(quelle, ziel, kennungen, abbruch, &mut melden)?;
    abschliessen(quelle, ziel, &k, kennungen, mindest_kopien, werkzeug, version, abbruch, None, melden)
}

/// Schritt 1 des Uploads: übertragen ([`aus_kopie_fortsetzbar`]; Vorhandenes bleibt, halbe Dateien werden fortgesetzt)
/// und dabei die Quelle ganz lesen: ihre Prüfsummen, gegen die Historie der Kamera geprüft, stehen in der Kaskade.
pub fn uebertragen(
    quelle: &Path,
    ziel: &Path,
    kennungen: &[crate::geraet::Kennung; 2],
    abbruch: &AtomicBool,
    mut melden: impl FnMut(crate::ablauf::Meldung),
) -> Result<Kaskade, String> {
    if kennungen[0].sicher && kennungen[1].sicher && kennungen[0].wert == kennungen[1].wert {
        return Err("Das Ziel liegt auf derselben Platte wie die Quelle; das wäre keine unabhängige Kopie.".into());
    }
    aus_kopie_fortsetzbar(quelle, ziel, abbruch, |m| melden(crate::ablauf::Meldung::Kopieren(m)))
}

/// Schritt 2 des Uploads, beliebig oft wiederholbar mit derselben Kaskade (z. B. nach einem Netzfehler beim Prüfen):
/// 1. das Ziel ganz ohne Cache zurücklesen und mit den Prüfsummen der Quelle vergleichen; was nicht stimmt, wird
///    entfernt und beim nächsten [`uebertragen`] neu übertragen,
/// 2. ASC MHL: neue Generation im Ziel (`transfer`); die Quelle bleibt unverändert,
/// 3. Freigabe aus beiden Kopien (`kennungen` = [Quelle, Ziel]).
///
/// `gelesen` zählt die zurückgelesenen Bytes (Fortschritt).
#[allow(clippy::too_many_arguments)]
pub fn abschliessen(
    quelle: &Path,
    ziel: &Path,
    k: &Kaskade,
    kennungen: &[crate::geraet::Kennung; 2],
    mindest_kopien: usize,
    werkzeug: &str,
    version: &str,
    abbruch: &AtomicBool,
    gelesen: Option<&std::sync::atomic::AtomicU64>,
    mut melden: impl FnMut(crate::ablauf::Meldung),
) -> Result<Hochgeladen, String> {
    if k.kopie.ziele.len() != 1 || k.kopie.ziele[0].ordner != ziel {
        return Err("Die Übertragung gehört zu einem anderen Ziel.".into());
    }
    let pfad = ziel.display().to_string();
    let mut melde = |i: usize| melden(crate::ablauf::Meldung::Pruefen { ziel: i + 1, pfad: &pfad });
    let mut urteil = match gelesen {
        Some(g) => crate::pruefen::zurueckpruefen_zaehlend(&k.kopie, true, abbruch, g, |i, _| melde(i)),
        None => crate::pruefen::zurueckpruefen(&k.kopie, true, abbruch, |i, _| melde(i)),
    }
    .map_err(|e| e.to_string())?;
    let mut neu = urteil.pop().ok_or("kein Urteil für das Ziel")?;
    let entfernt = if neu.gut() { Vec::new() } else { falsche_entfernen(ziel, &neu.abweichungen) };
    let quelle_gut = k.quelle_abweichungen.is_empty();
    if !quelle_gut {
        neu.kopierfehler.get_or_insert_with(|| "Quelle passt nicht zu den Prüfsummen der Kamera".into());
    }
    let mut urteile = vec![
        crate::pruefen::Urteil {
            ordner: quelle.to_path_buf(),
            geprueft: k.kopie.dateien.len(),
            abweichungen: k.quelle_abweichungen.clone(),
            kopierfehler: None,
        },
        neu,
    ];
    let angaben = crate::mhl::Angaben {
        werkzeug: werkzeug.into(),
        version: version.into(),
        zeit: chrono::Utc::now(),
        nur_pruefen: false,
    };
    // Nur das Ziel bekommt eine Generation (`transfer`); sie macht den Upload „fertig“ ([`upload_stand`]). Die Quelle
    // bleibt unverändert: Eine Generation dort wäre von der des Ziels nicht sicher zu unterscheiden.
    if urteile[1].gut() {
        if let Err(e) = crate::mhl::schreiben(&urteile[1].ordner, &k.kopie, &angaben) {
            urteile[1].kopierfehler = Some(format!("ASC MHL nicht geschrieben: {e}"));
        }
    }
    let umfang = crate::freigabe::Umfang {
        dateien: k.kopie.dateien.len(),
        ganze_karte: true,
        historie_abweichungen: k.quelle_abweichungen.len(),
    };
    let mut freigabe = crate::freigabe::beurteilen(&urteile, kennungen, mindest_kopien, umfang);
    if !entfernt.is_empty() {
        freigabe.hinweise.push(format!(
            "{} Datei(en) kamen falsch an und werden beim nächsten Fortsetzen neu übertragen: {}",
            entfernt.len(),
            entfernt.join(", ")
        ));
    }
    Ok(Hochgeladen { kopie: k.kopie.clone(), urteile, freigabe, entfernt })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn karte(w: &Path) {
        fs::create_dir_all(w.join("CLIPS")).unwrap();
        fs::write(w.join("CLIPS/A001C001.mxf"), vec![7u8; 4096]).unwrap();
        fs::write(w.join("CLIPS/A001C002.mxf"), vec![9u8; 2048]).unwrap();
    }

    fn erste_kopie(t: &Path) -> std::path::PathBuf {
        karte(&t.join("karte"));
        let a = t.join("ssd/A001R132");
        let k = kopieren(
            &Auftrag { quelle: t.join("karte"), ziele: vec![a.clone()], mit_md5: false, ..Default::default() },
            &AtomicBool::new(false),
            |_| {},
        )
        .unwrap();
        crate::mhl::schreiben(
            &a,
            &k,
            &crate::mhl::Angaben { werkzeug: "t".into(), version: "0".into(), ..Default::default() },
        )
        .unwrap();
        a
    }

    #[test]
    fn zweite_kopie_aus_der_ersten_gegen_die_karte_geprueft() {
        let t = tempfile::tempdir().unwrap();
        let a = erste_kopie(t.path());
        let b = t.path().join("nas/A001R132");
        let k = aus_kopie(&a, &b, &AtomicBool::new(false), |_| {}).unwrap();
        assert!(k.quelle_abweichungen.is_empty(), "{:?}", k.quelle_abweichungen.len());
        assert!(b.join("ascmhl").is_dir(), "Historie mitkopiert");
        assert!(b.join("CLIPS/A001C001.mxf").exists());
    }

    #[test]
    fn veraenderte_erste_kopie_wird_erkannt() {
        let t = tempfile::tempdir().unwrap();
        let a = erste_kopie(t.path());
        fs::write(a.join("CLIPS/A001C002.mxf"), vec![8u8; 2048]).unwrap(); // gleiche Grösse, anderer Inhalt
        fs::write(a.join("CLIPS/fremd.txt"), b"x").unwrap(); // ohne frühere Prüfsumme
        let k = aus_kopie(&a, &t.path().join("nas/A001R132"), &AtomicBool::new(false), |_| {}).unwrap();
        assert_eq!(k.quelle_abweichungen.len(), 2);
    }

    #[test]
    fn ohne_mhl_oder_bei_bestehendem_ziel_kein_start() {
        let t = tempfile::tempdir().unwrap();
        karte(&t.path().join("karte"));
        assert!(aus_kopie(&t.path().join("karte"), &t.path().join("x"), &AtomicBool::new(false), |_| {}).is_err());
        let a = erste_kopie(&t.path().join("zwei"));
        let b = t.path().join("nas/A001R132");
        fs::create_dir_all(&b).unwrap();
        fs::write(b.join("halb.mxf"), b"x").unwrap();
        assert!(aus_kopie(&a, &b, &AtomicBool::new(false), |_| {}).is_err());
    }

    #[test]
    fn upload_setzt_mitten_in_einer_grossen_datei_fort() {
        let t = tempfile::tempdir().unwrap();
        let q = t.path().join("karte");
        fs::create_dir_all(q.join("CLIPS")).unwrap();
        // 3,5 Blöcke: der Abbruch fällt mitten in die Datei.
        let gross: Vec<u8> = (0..(crate::BLOCK * 7 / 2)).map(|i| (i % 253) as u8).collect();
        fs::write(q.join("CLIPS/gross.xbin"), &gross).unwrap();
        fs::write(q.join("CLIPS/klein.csv"), b"1,2,3").unwrap();
        let ssd = t.path().join("ssd/S");
        let k = kopieren(
            &Auftrag { quelle: q.clone(), ziele: vec![ssd.clone()], ..Default::default() },
            &AtomicBool::new(false),
            |_| {},
        )
        .unwrap();
        crate::mhl::schreiben(
            &ssd,
            &k,
            &crate::mhl::Angaben { werkzeug: "t".into(), version: "0".into(), ..Default::default() },
        )
        .unwrap();
        let nas = t.path().join("nas/S");
        assert_eq!(upload_stand(&ssd, &nas), UploadStand::Neu);
        // Abbruch nach gut 2 Blöcken: halbe Datei bleibt stehen.
        let abbruch = std::sync::Arc::new(AtomicBool::new(false));
        let a2 = std::sync::Arc::clone(&abbruch);
        let r = aus_kopie_fortsetzbar(&ssd, &nas, &abbruch, move |m| {
            if let Meldung::Bytes { gelesen } = m {
                if gelesen >= 2 * crate::BLOCK as u64 + 5 {
                    a2.store(true, std::sync::atomic::Ordering::SeqCst);
                }
            }
        });
        assert!(r.is_err());
        let teil = nas.join(format!("CLIPS/gross.xbin.{}", crate::TEIL_ENDUNG));
        assert!(teil.is_file(), "halbe Datei bleibt für das Fortsetzen");
        assert!(matches!(upload_stand(&ssd, &nas), UploadStand::Unterbrochen { .. }), "{:?}", upload_stand(&ssd, &nas));
        // Ein verdorbenes Ende des Teils wird beim Fortsetzen überschrieben (letzter Block neu).
        let mut d = fs::read(&teil).unwrap();
        let l = d.len();
        d[l - 1] ^= 0xFF;
        fs::write(&teil, &d).unwrap();
        let k = aus_kopie_fortsetzbar(&ssd, &nas, &AtomicBool::new(false), |_| {}).unwrap();
        assert!(k.quelle_abweichungen.is_empty());
        let urteile = crate::pruefen::zurueckpruefen(&k.kopie, true, &AtomicBool::new(false), |_, _| {}).unwrap();
        assert!(urteile[0].gut(), "{:?}", urteile[0].abweichungen);
        assert_eq!(fs::read(nas.join("CLIPS/gross.xbin")).unwrap(), gross);
        crate::mhl::schreiben(
            &nas,
            &k.kopie,
            &crate::mhl::Angaben { werkzeug: "t".into(), version: "0".into(), ..Default::default() },
        )
        .unwrap();
        assert_eq!(upload_stand(&ssd, &nas), UploadStand::Fertig);
        assert!(
            aus_kopie_fortsetzbar(&ssd, &nas, &AtomicBool::new(false), |_| {}).is_err(),
            "fertig: nicht noch einmal"
        );
    }

    #[test]
    fn verdorbener_teil_mitten_drin_faellt_beim_zuruecklesen_auf_und_wird_neu_uebertragen() {
        let t = tempfile::tempdir().unwrap();
        let q = t.path().join("karte");
        fs::create_dir_all(&q).unwrap();
        let gross: Vec<u8> = (0..(crate::BLOCK * 3)).map(|i| (i % 241) as u8).collect();
        fs::write(q.join("gross.xbin"), &gross).unwrap();
        let ssd = t.path().join("ssd/S");
        let k = kopieren(
            &Auftrag { quelle: q.clone(), ziele: vec![ssd.clone()], ..Default::default() },
            &AtomicBool::new(false),
            |_| {},
        )
        .unwrap();
        crate::mhl::schreiben(
            &ssd,
            &k,
            &crate::mhl::Angaben { werkzeug: "t".into(), version: "0".into(), ..Default::default() },
        )
        .unwrap();
        let nas = t.path().join("nas/S");
        // Halber Teil mit einem gekippten Byte im ersten Block (den das Fortsetzen behält).
        fs::create_dir_all(&nas).unwrap();
        let mut teil = gross[..crate::BLOCK * 2 + 100].to_vec();
        teil[10] ^= 1;
        fs::write(nas.join(format!("gross.xbin.{}", crate::TEIL_ENDUNG)), &teil).unwrap();
        let k = aus_kopie_fortsetzbar(&ssd, &nas, &AtomicBool::new(false), |_| {}).unwrap();
        let u = crate::pruefen::zurueckpruefen(&k.kopie, true, &AtomicBool::new(false), |_, _| {}).unwrap();
        assert!(!u[0].gut(), "das Zurücklesen findet das gekippte Byte");
        assert_eq!(falsche_entfernen(&nas, &u[0].abweichungen), vec!["gross.xbin".to_string()]);
        let k = aus_kopie_fortsetzbar(&ssd, &nas, &AtomicBool::new(false), |_| {}).unwrap();
        let u = crate::pruefen::zurueckpruefen(&k.kopie, true, &AtomicBool::new(false), |_, _| {}).unwrap();
        assert!(u[0].gut());
        assert_eq!(fs::read(nas.join("gross.xbin")).unwrap(), gross);
    }

    #[test]
    fn quelle_mit_neuer_generation_nach_halbem_upload() {
        let t = tempfile::tempdir().unwrap();
        let a = erste_kopie(t.path());
        let b = t.path().join("nas/A001R132");
        // Halber Upload: Clips und Historie da, Prüfung nie fertig.
        fs::create_dir_all(b.join("CLIPS")).unwrap();
        fs::copy(a.join("CLIPS/A001C001.mxf"), b.join("CLIPS/A001C001.mxf")).unwrap();
        for e in fs::read_dir(a.join("ascmhl")).unwrap().flatten() {
            fs::create_dir_all(b.join("ascmhl")).unwrap();
            fs::copy(e.path(), b.join("ascmhl").join(e.file_name())).unwrap();
        }
        // Die Quelle wird inzwischen nachgeprüft (neue Generation, Kette ändert sich).
        let k = kopieren(
            &Auftrag { quelle: a.clone(), vorhandene: vec![a.clone()], ..Default::default() },
            &AtomicBool::new(false),
            |_| {},
        )
        .unwrap();
        crate::mhl::schreiben(
            &a,
            &k,
            &crate::mhl::Angaben { werkzeug: "t".into(), version: "0".into(), nur_pruefen: true, ..Default::default() },
        )
        .unwrap();
        assert_eq!(crate::mhl::generationen_lesen(&a).unwrap().len(), 2, "Quelle hat eine Generation mehr");
        assert!(matches!(upload_stand(&a, &b), UploadStand::Unterbrochen { .. }), "{:?}", upload_stand(&a, &b));
        let kennung = |w: &str| crate::geraet::Kennung {
            wert: w.into(),
            sicher: true,
            art: crate::geraet::Art::Platte,
            seriennummer: None,
            beschreibung: String::new(),
        };
        let h = hochladen(&a, &b, &[kennung("a"), kennung("b")], 2, "t", "0", &AtomicBool::new(false), |_| {}).unwrap();
        assert!(h.freigabe.sicher, "{:?}", h.freigabe);
        assert_eq!(upload_stand(&a, &b), UploadStand::Fertig);
    }

    #[test]
    fn fremde_dateien_im_upload_ziel() {
        let t = tempfile::tempdir().unwrap();
        let a = erste_kopie(t.path());
        let b = t.path().join("nas/A001R132");
        fs::create_dir_all(&b).unwrap();
        fs::write(b.join("fremd.mxf"), b"x").unwrap();
        assert!(matches!(upload_stand(&a, &b), UploadStand::Abweichend { .. }));
        assert!(aus_kopie_fortsetzbar(&a, &b, &AtomicBool::new(false), |_| {}).is_err());
    }
}
