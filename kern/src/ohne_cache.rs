//! Zurücklesen am Zwischenspeicher des Betriebssystems vorbei.
//!
//! Ohne das könnte ein Ziel „geprüft“ sein, obwohl nur die Kopie im RAM gelesen wurde.
//! - macOS: `F_NOCACHE` beim Schreiben und Lesen, die Blöcke landen gar nicht erst im Cache.
//! - Linux: nach `fsync` die Seiten der Datei mit `POSIX_FADV_DONTNEED` verwerfen, dann lesen.
//! - Windows: `FILE_FLAG_NO_BUFFERING` mit ausgerichtetem Puffer.

use std::fs::File;
use std::io;
use std::path::Path;

use crate::pruefsumme::{Pruefsumme, Rechner};
use crate::BLOCK;

/// Öffnet eine Zieldatei zum Schreiben. Unter macOS ohne Cache, damit das Zurücklesen von der Platte kommt.
pub(crate) fn zum_schreiben(pfad: &Path) -> io::Result<File> {
    let datei = std::fs::OpenOptions::new().write(true).create_new(true).open(pfad)?;
    #[cfg(target_os = "macos")]
    kein_cache(&datei)?;
    Ok(datei)
}

/// Öffnet eine halb geschriebene Datei zum Weiterschreiben: auf `laenge` gekürzt, Schreibposition am Ende
/// (Upload fortsetzen, `kopie::Auftrag::teile_fortsetzen`).
pub(crate) fn zum_fortschreiben(pfad: &Path, laenge: u64) -> io::Result<File> {
    use std::io::{Seek, SeekFrom};
    let mut datei = std::fs::OpenOptions::new().write(true).open(pfad)?;
    datei.set_len(laenge)?;
    datei.seek(SeekFrom::Start(laenge))?;
    #[cfg(target_os = "macos")]
    kein_cache(&datei)?;
    Ok(datei)
}

#[cfg(target_os = "macos")]
fn kein_cache(datei: &File) -> io::Result<()> {
    use std::os::fd::AsRawFd;
    // SAFETY: gültiger Dateideskriptor, F_NOCACHE nimmt eine Zahl.
    let r = unsafe { libc::fcntl(datei.as_raw_fd(), libc::F_NOCACHE, 1) };
    if r == -1 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

/// Öffnet eine Quelldatei zum ersten Lesen. macOS: ohne Cache, damit ein späteres zweites Lesen wirklich von
/// der Karte kommt und nicht aus dem RAM. Linux: vorhandene Seiten verwerfen. Windows: normal (das zweite Lesen
/// läuft dort ohnehin mit `NO_BUFFERING`).
pub(crate) fn zum_lesen(pfad: &Path) -> io::Result<File> {
    let datei = File::open(pfad)?;
    #[cfg(target_os = "macos")]
    kein_cache(&datei)?;
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        use std::os::fd::AsRawFd;
        // SAFETY: gültiger Deskriptor; 0/0 = ganze Datei.
        unsafe { libc::posix_fadvise(datei.as_raw_fd(), 0, 0, libc::POSIX_FADV_DONTNEED) };
    }
    Ok(datei)
}

/// Bringt die Verzeichniseinträge eines Ordners auf die Platte (Umbenennen, neue Dateien).
/// `sync_all` auf einer Datei sichert nur ihren Inhalt. macOS: `sync_all` ist dort `F_FULLFSYNC`.
pub(crate) fn ordner_sichern(ordner: &Path) -> io::Result<()> {
    #[cfg(unix)]
    let ergebnis = File::open(ordner)?.sync_all();
    #[cfg(windows)]
    let ergebnis = {
        use std::os::windows::fs::OpenOptionsExt;
        // Ordner lassen sich unter Windows nur mit FILE_FLAG_BACKUP_SEMANTICS öffnen.
        std::fs::OpenOptions::new().write(true).custom_flags(0x0200_0000).open(ordner)?.sync_all()
    };
    match ergebnis {
        // Manche Dateisysteme (SMB, exFAT-Treiber) kennen kein Sichern von Ordnern; der Inhalt ist dann schon gesichert.
        // Windows über SMB meldet dafür ERROR_INVALID_FUNCTION (1, „Unzulässige Funktion“; Marlon, 15.10.2026: Einlesen
        // auf \\TRUENAS\Footage scheiterte daran), ERROR_NOT_SUPPORTED (50) oder ERROR_INVALID_PARAMETER (87).
        Err(e) if ordner_sichern_unbekannt(&e) => Ok(()),
        r => r,
    }
}

/// Kennt das Dateisystem kein Sichern von Ordnern?
fn ordner_sichern_unbekannt(e: &io::Error) -> bool {
    matches!(e.kind(), io::ErrorKind::InvalidInput | io::ErrorKind::Unsupported | io::ErrorKind::PermissionDenied)
        || (cfg!(windows) && matches!(e.raw_os_error(), Some(1 | 50 | 87)))
        || nicht_unterstuetzt_unix(e)
}

/// macOS über SMB meldet beim Sichern eines Ordners ENOTSUP (45, „Operation not supported“; Marlon, 16.10.2026:
/// Löschen auf dem NAS brach daran ab). Rust ordnet das keiner Fehlerart zu.
#[cfg(unix)]
fn nicht_unterstuetzt_unix(e: &io::Error) -> bool {
    e.raw_os_error().is_some_and(|c| c == libc::ENOTSUP || c == libc::EOPNOTSUPP)
}

#[cfg(not(unix))]
fn nicht_unterstuetzt_unix(_: &io::Error) -> bool {
    false
}

/// Bringt den Inhalt einer Datei auf die Platte. macOS: `sync_all` ist `F_FULLFSYNC`; über SMB (NAS) meldet das
/// ENOTSUP (45; Marlon, 16.10.2026: Löschen und Schreiben auf dem NAS brachen daran ab). Dann das gewöhnliche `fsync`,
/// das der Mac an den Server weitergibt; kennt auch das Dateisystem das nicht, ist es vom Server schon gesichert.
pub(crate) fn datei_sichern(f: &File) -> io::Result<()> {
    match f.sync_all() {
        Err(e) if nicht_unterstuetzt_unix(&e) => fsync_einfach(f),
        r => r,
    }
}

#[cfg(unix)]
fn fsync_einfach(f: &File) -> io::Result<()> {
    use std::os::fd::AsRawFd;
    // SAFETY: gültiger Deskriptor der offenen Datei.
    if unsafe { libc::fsync(f.as_raw_fd()) } == 0 {
        return Ok(());
    }
    let e = io::Error::last_os_error();
    if nicht_unterstuetzt_unix(&e) {
        Ok(())
    } else {
        Err(e)
    }
}

#[cfg(not(unix))]
fn fsync_einfach(_: &File) -> io::Result<()> {
    Ok(())
}

/// Schreibt eine Datei vollständig und bringt Inhalt und Ordnereintrag auf die Platte.
pub fn sicher_schreiben(pfad: &Path, inhalt: &[u8]) -> io::Result<()> {
    use std::io::Write;
    let mut f = File::create(pfad)?;
    f.write_all(inhalt)?;
    datei_sichern(&f)?;
    if let Some(o) = pfad.parent() {
        ordner_sichern(o)?;
    }
    Ok(())
}

/// Liest eine Datei vollständig ohne Cache und gibt Prüfsumme und Länge zurück.
pub(crate) fn pruefsumme(pfad: &Path, mit_md5: bool) -> io::Result<(Pruefsumme, u64)> {
    pruefsumme_zaehlend(pfad, mit_md5, None)
}

/// Wie [`pruefsumme`]; zählt die gelesenen Bytes zusätzlich in `gelesen` (Fortschritt für die Anzeige).
pub(crate) fn pruefsumme_zaehlend(
    pfad: &Path,
    mit_md5: bool,
    gelesen: Option<&std::sync::atomic::AtomicU64>,
) -> io::Result<(Pruefsumme, u64)> {
    let mut rechner = Rechner::neu(mit_md5);
    let laenge = lesen(pfad, |block| {
        rechner.dazu(block);
        if let Some(g) = gelesen {
            g.fetch_add(block.len() as u64, std::sync::atomic::Ordering::Relaxed);
        }
    })?;
    Ok((rechner.fertig(), laenge))
}

#[cfg(unix)]
fn lesen(pfad: &Path, mut je_block: impl FnMut(&[u8])) -> io::Result<u64> {
    use std::io::Read;
    let mut datei = File::open(pfad)?;
    #[cfg(target_os = "macos")]
    kein_cache(&datei)?;
    #[cfg(not(target_os = "macos"))]
    {
        use std::os::fd::AsRawFd;
        // SAFETY: gültiger Deskriptor; 0/0 = ganze Datei.
        unsafe { libc::posix_fadvise(datei.as_raw_fd(), 0, 0, libc::POSIX_FADV_DONTNEED) };
    }
    let mut puffer = vec![0u8; BLOCK];
    let mut laenge = 0u64;
    loop {
        let n = datei.read(&mut puffer)?;
        if n == 0 {
            break;
        }
        je_block(&puffer[..n]);
        laenge += n as u64;
    }
    Ok(laenge)
}

#[cfg(windows)]
fn lesen(pfad: &Path, mut je_block: impl FnMut(&[u8])) -> io::Result<u64> {
    use std::alloc::{alloc, dealloc, Layout};
    use std::io::Read;
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::{FILE_FLAG_NO_BUFFERING, FILE_FLAG_SEQUENTIAL_SCAN};

    let mut datei = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_NO_BUFFERING | FILE_FLAG_SEQUENTIAL_SCAN)
        .open(pfad)?;

    // NO_BUFFERING verlangt Puffer und Lesegrösse als Vielfache der Sektorgrösse; 4096 deckt 512 und 4K ab.
    let layout = Layout::from_size_align(BLOCK, 4096).expect("gültiges Layout");
    // SAFETY: Layout hat Grösse > 0; der Puffer wird unten wieder freigegeben.
    let zeiger = unsafe { alloc(layout) };
    if zeiger.is_null() {
        return Err(io::Error::new(io::ErrorKind::OutOfMemory, "Lesepuffer"));
    }
    struct Frei(*mut u8, Layout);
    impl Drop for Frei {
        fn drop(&mut self) {
            // SAFETY: mit demselben Layout angelegt.
            unsafe { dealloc(self.0, self.1) }
        }
    }
    let _frei = Frei(zeiger, layout);
    // SAFETY: zeiger zeigt auf BLOCK Bytes, die nur hier benutzt werden.
    let puffer = unsafe { std::slice::from_raw_parts_mut(zeiger, BLOCK) };

    let mut laenge = 0u64;
    loop {
        let n = datei.read(puffer)?;
        if n == 0 {
            break;
        }
        je_block(&puffer[..n]);
        laenge += n as u64;
    }
    Ok(laenge)
}

#[cfg(test)]
mod ordner_tests {
    use super::*;

    #[test]
    fn unbekanntes_sichern_von_ordnern_ist_kein_fehler() {
        assert!(ordner_sichern_unbekannt(&io::Error::from(io::ErrorKind::Unsupported)));
        if cfg!(windows) {
            assert!(ordner_sichern_unbekannt(&io::Error::from_raw_os_error(1)), "SMB unter Windows");
        }
        assert!(!ordner_sichern_unbekannt(&io::Error::from(io::ErrorKind::NotFound)));
    }
}
