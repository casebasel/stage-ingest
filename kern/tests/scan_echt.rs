//! Ampel an echten Scans der PortalCam (nur lesen, nie im Repo): `SCAN_REFERENZ=<Ordner mit Scanordnern>
//! cargo test -p ingest-kern --test scan_echt -- --nocapture`. Ohne die Variable läuft nichts.

#[test]
fn echte_scans() {
    let Some(wurzel) = std::env::var_os("SCAN_REFERENZ") else { return };
    let mut ordner: Vec<_> =
        std::fs::read_dir(wurzel).unwrap().flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
    ordner.sort();
    for o in ordner {
        let t = std::time::Instant::now();
        let p = ingest_kern::scan::pruefen(&o);
        println!("{}: {:?} in {:?}", o.file_name().unwrap().to_string_lossy(), p.ampel, t.elapsed());
        for b in &p.befunde {
            println!("  {:?}: {}", b.stufe, b.text);
        }
        println!("  {:?}", p.kennzahlen);
    }
}
