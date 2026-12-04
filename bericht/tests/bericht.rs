use std::fs;
use std::sync::atomic::AtomicBool;

use ingest_bericht::{pdf, Angaben};
use ingest_kern::freigabe::{beurteilen, Umfang};
use ingest_kern::geraet::{Art, Kennung};
use ingest_kern::kopie::{kopieren, Auftrag};
use ingest_kern::pruefen::zurueckpruefen;

#[test]
fn bericht_wird_gesetzt() {
    let t = tempfile::tempdir().unwrap();
    let karte = t.path().join("A001R132");
    fs::create_dir_all(&karte).unwrap();
    for i in 1..=40 {
        fs::write(karte.join(format!("A001C{i:03}_261007_R132.mov")), vec![i as u8; 10_000 + i]).unwrap();
    }
    fs::write(karte.join("A001R132.ale"), b"Heading\n").unwrap();
    let auftrag = Auftrag {
        quelle: karte,
        ziele: vec![t.path().join("nas/A001R132"), t.path().join("ssd/A001R132")],
        mit_md5: true,
        ..Default::default()
    };
    let kopie = kopieren(&auftrag, &AtomicBool::new(false), |_| {}).unwrap();
    let urteile = zurueckpruefen(&kopie, true, &AtomicBool::new(false), |_, _| {}).unwrap();
    let kennungen = vec![
        Kennung {
            wert: "netz:nas".into(),
            sicher: true,
            art: Art::Netz,
            seriennummer: None,
            beschreibung: "Netzlaufwerk //nas/Footage".into(),
        },
        Kennung {
            wert: "platte:4".into(),
            sicher: true,
            art: Art::Platte,
            seriennummer: Some("S6XNNF0W123456".into()),
            beschreibung: "Samsung PSSD T7".into(),
        },
    ];
    let freigabe = beurteilen(
        &urteile,
        &kennungen,
        2,
        Umfang { dateien: kopie.dateien.len(), ganze_karte: true, historie_abweichungen: 0 },
    );
    let pdf = pdf(
        &kopie,
        &urteile,
        &kennungen,
        &freigabe,
        1,
        &Angaben {
            version: "0.1.0",
            mit_md5: true,
            projekt: vec![("Regie".into(), "Ada Lovelace".into())],
            // Abschnitt „Clips“ mit echten JPEGs (drei Bilder wie im Ingest).
            clips: vec![ingest_bericht::ClipBericht {
                name: "A001C001_261007_R132".into(),
                werte: "EI 800 · 5600 K · Tint 0 · ARRI 709 · LogC3".into(),
                bilder: vec![jpeg(); 3],
            }],
            scan: None,
        },
    )
    .unwrap();
    assert!(pdf.starts_with(b"%PDF"));
    if let Ok(ziel) = std::env::var("BERICHT_PROBE") {
        fs::write(ziel, &pdf).unwrap();
    }
    // Derselbe Bericht als Scan der PortalCam: Abschnitt „Scan-Prüfung“ mit Ampel.
    let scan = pdf_scan(&kopie, &urteile, &kennungen, &freigabe);
    assert!(scan.starts_with(b"%PDF"));
    if let Ok(ziel) = std::env::var("BERICHT_PROBE_SCAN") {
        fs::write(ziel, &scan).unwrap();
    }
}

fn pdf_scan(
    kopie: &ingest_kern::kopie::Kopie,
    urteile: &[ingest_kern::pruefen::Urteil],
    kennungen: &[ingest_kern::geraet::Kennung],
    freigabe: &ingest_kern::freigabe::Freigabe,
) -> Vec<u8> {
    pdf(
        kopie,
        urteile,
        kennungen,
        freigabe,
        0,
        &Angaben {
            version: "0.1.0",
            mit_md5: true,
            projekt: vec![],
            clips: vec![],
            scan: Some(ingest_bericht::ScanBericht {
                ampel: "gelb".into(),
                befunde: vec![["gelb".into(), "Lücke von 2.1 s in der Trajektorie (nach 100 s)".into()]],
                werte: vec![
                    ["Scan-Dauer".into(), "385 s".into()],
                    ["Trajektorie".into(), "369,9 s · 3700 Posen".into()],
                ],
            }),
        },
    )
    .unwrap()
}

/// Kleines JPEG (16 x 9, grau) für den Abschnitt „Clips“.
fn jpeg() -> Vec<u8> {
    let mut aus = Vec::new();
    image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(16, 9, image::Rgb([120, 120, 120])))
        .write_to(&mut std::io::Cursor::new(&mut aus), image::ImageFormat::Jpeg)
        .unwrap();
    aus
}
