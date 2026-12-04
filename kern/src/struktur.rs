//! Ordnerstruktur eines Drehs (`docs/KONZEPT.md`, Kapitel 5, von Marlon bestätigt am 07.10.2026; Projekt =
//! Filmprojekt aus der gemeinsamen Supabase, Systemkarte 58963fa):
//!
//! ```text
//! <KURZNAME>/<Datum>_<Dreh>/          Kurzname des Projekts, z. B. HAPPY_END
//!   01_KAMERA/<Karte>/      Karte 1:1 + ascmhl/
//!   02_PLATES/              Verweise auf Clips, Referenzfotos, HDRI (Phase 2)
//!   03_TON/
//!   04_BERICHTE/            PDF-Berichte
//!   05_METADATEN/           ALE, Bewegungsdaten pro Clip (Phase 2)
//!   07_RENDER/              Renders aus Unreal; gehört der Stage (Plugin 0.18.0, 17.10.2026), der Ingest schreibt nie hinein
//!   11_SCAN/<Scanordner>/   Gaussian-Splat-Scans der PortalCam, je Scan 1:1 + ascmhl/ (Marlon 04.12.2026)
//! ```

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub const KAMERA: &str = "01_KAMERA";
pub const PLATES: &str = "02_PLATES";
pub const TON: &str = "03_TON";
pub const BERICHTE: &str = "04_BERICHTE";
pub const METADATEN: &str = "05_METADATEN";
/// Scans der PortalCam (XGRIDS), je Scan ein Ordner wie auf der Kamera (Systemkarte BESITZ, 04.12.2026).
pub const SCAN: &str = "11_SCAN";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Dreh {
    /// Filmprojekt (z. B. „Happy End“).
    pub projekt: String,
    /// Fester Kurzname eines angelegten Projekts (gemeinsame Supabase). Fehlt er, wird er aus `projekt` vorgeschlagen.
    #[serde(default)]
    pub kurzname: Option<String>,
    /// `JJJJ-MM-TT`
    pub datum: String,
    pub name: String,
    /// Fester Kurzname des Drehorts (`dreh.kurzname`, Systemkarte 237050d, ab Migration 0017, z. B. `RHEINUFER`,
    /// `STUDIO`). Er ist der Ordnername; ohne ihn gilt wie bisher `name`.
    #[serde(default)]
    pub ort_kurzname: Option<String>,
}

/// Macht einen Namen für Ordner auf exFAT, NTFS, APFS und SMB tauglich: verbotene Zeichen weg,
/// keine Punkte oder Leerzeichen am Ende (Windows), Umlaute bleiben.
pub fn ordnername(s: &str) -> String {
    let sauber: String = s
        .chars()
        .map(|c| if c.is_control() || r#"<>:"/\|?*"#.contains(c) { '_' } else { c })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let sauber = sauber.trim_matches(|c| c == '.' || c == ' ').to_owned();
    if sauber.is_empty() {
        "ohne Namen".into()
    } else {
        sauber
    }
}

/// Kurzname-Vorschlag aus dem Projektnamen, gemeinsame Regel von Plate Assistant und Paket `stage-projekt`
/// (Systemkarte 3e1050f): 1. ä ö ü Ä Ö Ü ß ẞ → ae oe ue AE OE UE ss SS, 2. NFD, Akzente (Mn) weg,
/// 3. Grossbuchstaben, 4. jede Folge anderer Zeichen als A–Z/0–9 → ein `_`, vorn/hinten keins,
/// 5. höchstens 32 Zeichen (0034, vorher 24), danach kein `_` am Ende, 6. unter 2 Zeichen: kein Vorschlag (`None`).
/// Ein angelegtes Projekt hat seinen festen Kurznamen; dieser Vorschlag gilt nur für Text ohne Projekt.
pub fn kurzname_vorschlag(name: &str) -> Option<String> {
    kurzname_vorschlag_bis(name, 32)
}

/// Wie [`kurzname_vorschlag`], aber höchstens `laenge` Zeichen (Drehort-Kurzname: 12, Systemkarte 64185e7).
pub fn kurzname_vorschlag_bis(name: &str, laenge: usize) -> Option<String> {
    use unicode_normalization::char::is_combining_mark;
    use unicode_normalization::UnicodeNormalization;
    let ersetzt: String = name
        .chars()
        .map(|c| match c {
            'ä' => "ae".into(),
            'ö' => "oe".into(),
            'ü' => "ue".into(),
            'Ä' => "AE".into(),
            'Ö' => "OE".into(),
            'Ü' => "UE".into(),
            'ß' => "ss".into(),
            'ẞ' => "SS".into(),
            c => c.to_string(),
        })
        .collect();
    let gross: String = ersetzt.nfd().filter(|c| !is_combining_mark(*c)).collect::<String>().to_uppercase();
    let mut kurz = String::new();
    for c in gross.chars() {
        if c.is_ascii_uppercase() || c.is_ascii_digit() {
            kurz.push(c);
        } else if !kurz.is_empty() && !kurz.ends_with('_') {
            kurz.push('_');
        }
    }
    let kurz: String = kurz.chars().take(laenge).collect();
    let kurz = kurz.trim_end_matches('_').to_string();
    (kurz.len() >= 2).then_some(kurz)
}

/// Ordnername des Projekts aus Text (solange kein angelegtes Projekt gewählt ist).
pub fn kurzname(projekt: &str) -> String {
    kurzname_vorschlag(projekt).unwrap_or_else(|| "OHNE_PROJEKT".into())
}

/// Ordner des Drehs: `<basis>/<KURZNAME>/<Datum>_<DREHORT-KURZNAME>` (ohne festen Drehort-Kurznamen: Name des Drehorts).
pub fn drehordner(basis: &Path, dreh: &Dreh) -> PathBuf {
    let kurz = dreh.kurzname.clone().filter(|k| !k.is_empty()).unwrap_or_else(|| kurzname(&dreh.projekt));
    let ort = dreh.ort_kurzname.as_deref().filter(|k| !k.trim().is_empty()).unwrap_or(&dreh.name);
    basis.join(ordnername(&kurz)).join(format!("{}_{}", ordnername(&dreh.datum), ordnername(ort)))
}

/// Zielordner einer Karte im Dreh: `<Dreh>/01_KAMERA/<Karte>`.
pub fn kartenziel(basis: &Path, dreh: &Dreh, karte: &str) -> PathBuf {
    drehordner(basis, dreh).join(KAMERA).join(ordnername(karte))
}

/// Zielordner eines Scans im Dreh: `<Dreh>/11_SCAN/<Scanordner>` (Name wie auf der Kamera).
pub fn scanziel(basis: &Path, dreh: &Dreh, scan: &str) -> PathBuf {
    drehordner(basis, dreh).join(SCAN).join(ordnername(scan))
}

/// Wohin der Bericht einer Karte (oder eines Scans) gehört: in einer Drehstruktur nach `04_BERICHTE/`, sonst neben
/// den Kartenordner.
pub fn berichtordner(kartenziel: &Path) -> PathBuf {
    neben(kartenziel, BERICHTE)
}

/// Wohin ALE und Bewegungsdaten einer Karte gehören: in einer Drehstruktur nach `05_METADATEN/`, sonst neben den Kartenordner.
pub fn metadatenordner(kartenziel: &Path) -> PathBuf {
    neben(kartenziel, METADATEN)
}

fn neben(kartenziel: &Path, ordner: &str) -> PathBuf {
    match kartenziel.parent() {
        Some(kamera) if kamera.file_name().is_some_and(|n| n == KAMERA || n == SCAN) => {
            kamera.parent().map(|d| d.join(ordner)).unwrap_or_else(|| kamera.to_path_buf())
        }
        Some(eltern) => eltern.to_path_buf(),
        None => kartenziel.to_path_buf(),
    }
}

/// Legt die Ordner des Drehs an (bestehende bleiben unberührt).
pub fn anlegen(drehordner: &Path) -> std::io::Result<()> {
    for o in [KAMERA, PLATES, TON, BERICHTE, METADATEN] {
        std::fs::create_dir_all(drehordner.join(o))?;
    }
    Ok(())
}

/// Nächster vorhandener Ordner auf dem Weg nach oben (für Prüfungen an Zielen, die noch nicht existieren).
pub fn vorhandener_vorfahr(pfad: &Path) -> Option<&Path> {
    pfad.ancestors().find(|p| p.is_dir())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn namen_werden_tauglich() {
        assert_eq!(ordnername("Tatort: Basel / Rhein?"), "Tatort_ Basel _ Rhein_");
        assert_eq!(ordnername("  Mövenpick  Spot . "), "Mövenpick Spot");
        assert_eq!(ordnername("..."), "ohne Namen");
    }

    #[test]
    fn kurznamen() {
        assert_eq!(kurzname("Happy End"), "HAPPY_END");
        assert_eq!(kurzname("  Mövenpick – Spot 2 "), "MOEVENPICK_SPOT_2");
        assert_eq!(kurzname("Café Größe"), "CAFE_GROESSE");
        assert_eq!(kurzname("Ñandú Señor"), "NANDU_SENOR");
        assert_eq!(kurzname("???"), "OHNE_PROJEKT");
        assert_eq!(kurzname_vorschlag("X"), None);
        assert_eq!(
            kurzname_vorschlag("Die unendliche Geschichte der Stadt").as_deref(),
            Some("DIE_UNENDLICHE_GESCHICHTE_DER_ST")
        );
        // 32. Zeichen wäre „_“: wird abgeschnitten
        assert_eq!(
            kurzname_vorschlag("Abcdefghijklmnopqrstuvwxyzabcde f").as_deref(),
            Some("ABCDEFGHIJKLMNOPQRSTUVWXYZABCDE")
        );
    }

    #[test]
    fn drehort_kurzname_hoechstens_12() {
        assert_eq!(kurzname_vorschlag_bis("Rheinufer Kleinbasel", 12).as_deref(), Some("RHEINUFER_KL"));
        assert_eq!(kurzname_vorschlag_bis("Münsterplatz", 12).as_deref(), Some("MUENSTERPLAT"));
        assert_eq!(kurzname_vorschlag_bis("Hof B", 12).as_deref(), Some("HOF_B"));
    }

    #[test]
    fn struktur_und_bericht() {
        let mut d = Dreh {
            projekt: "Happy End".into(),
            kurzname: None,
            datum: "2026-10-28".into(),
            name: "Rheinufer".into(),
            ort_kurzname: None,
        };
        let z = kartenziel(Path::new("/nas/Footage"), &d, "A001R132");
        assert_eq!(z, Path::new("/nas/Footage/HAPPY_END/2026-10-28_Rheinufer/01_KAMERA/A001R132"));
        assert_eq!(berichtordner(&z), Path::new("/nas/Footage/HAPPY_END/2026-10-28_Rheinufer/04_BERICHTE"));
        assert_eq!(metadatenordner(&z), Path::new("/nas/Footage/HAPPY_END/2026-10-28_Rheinufer/05_METADATEN"));
        // Mit festem Drehort-Kurznamen (ab 0017) heisst der Ordner danach, auch wenn der Name sich ändert.
        d.ort_kurzname = Some("RHEINUFER".into());
        d.name = "Rheinufer Kleinbasel".into();
        assert_eq!(
            kartenziel(Path::new("/nas/Footage"), &d, "A001R132"),
            Path::new("/nas/Footage/HAPPY_END/2026-10-28_RHEINUFER/01_KAMERA/A001R132")
        );
        // Ohne Struktur bleibt der Bericht neben dem Kartenordner.
        assert_eq!(berichtordner(Path::new("/ssd/A001R132")), Path::new("/ssd"));
    }
}
