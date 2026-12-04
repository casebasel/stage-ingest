// Scans der PortalCam (Marlon 04.12.2026): Einlesen Kamera → lokale Platten (externe SSD) und Upload SSD → NAS im
// Hintergrund. Liegt über den Seiten wie lauf.tsx: ein Seitenwechsel unterbricht nichts, und der Upload läuft weiter,
// wenn die Kamera schon wieder scannt. Der Kern sperrt selbst: ein Einlesen zur Zeit, ein Upload zur Zeit, derselbe
// Scan nie in beidem.
import { createContext, useContext, useEffect, useRef, useState, type ReactNode } from "react";
import { invoke } from "@tauri-apps/api/core";
import {
  abbrechen as kernAbbrechen,
  aufFortschritt,
  aufHochladen,
  scanEinlesen,
  scanHochladen,
  scanHochladenAbbrechen,
  scanziele,
  zieleStand,
  zielGeraete,
  type Dreh,
  type ScanAufKamera,
  type ScanEinlesenErgebnis,
  type Stufe,
  type UploadErgebnis,
} from "./kern";
import { gemerkt, merken, useEinstellungen } from "./einstellungen";
import { useLauf } from "./lauf";

export type EinlesenPosten = { scan: ScanAufKamera; dreh: Dreh };
export type EinlesenZeile = {
  scan: string;
  zustand: "wartet" | "laeuft" | "fertig" | "fehler";
  ergebnis?: ScanEinlesenErgebnis;
  fehler?: string;
  /** Ordner existiert schon und passt nicht: auf Wunsch zur Seite legen (umbenennen, nie löschen). */
  konflikt?: { ziel: string; grund: string };
};
export type UploadPosten = {
  quelle: string;
  scan: string;
  stufe: Stufe;
  mindestKopien: number;
  zustand: "wartet" | "laeuft" | "fertig" | "unterbrochen" | "angehalten" | "fehler";
  ergebnis?: UploadErgebnis;
  fehler?: string;
  /** Unterbrochen (Netz weg): nächster Versuch ab dieser Zeit (ms). */
  naechster?: number;
};
export type Fortgang = { scan: string; phase: "kopieren" | "pruefen"; bytes: number; gesamt: number; beginn: number; datei: string | null };

/** Reihenfolge der Stufen auf der Ada: nie eine niedrigere bestellen. */
export const STUFEN: Stufe[] = ["import", "slam", "voll"];
const hoeher = (a: Stufe, b: Stufe) => (STUFEN.indexOf(a) > STUFEN.indexOf(b) ? a : b);

/** Nach einem Netzfehler setzt der Upload so lange später von selbst fort. */
const WIEDER_MS = 60_000;

function useScansHalten() {
  const e = useEinstellungen();
  const lauf = useLauf();

  // Ablagen: lokale Platten fürs Einlesen, das NAS (Netzlaufwerk) als Upload-Ziel. Das NAS wird gemerkt, damit es auch
  // dann als NAS gilt, wenn es unterwegs gerade nicht verbunden ist.
  const [nasBasis, setNasBasis] = useState<string | null>(() => gemerkt<string | null>("scanNas", null));
  const [nasErreichbar, setNasErreichbar] = useState(false);
  const [lokaleBasen, setLokaleBasen] = useState<string[]>([]);
  const [basenZaehler, setBasenZaehler] = useState(0);
  useEffect(() => {
    let aktuell = true;
    zielGeraete(e.ziele)
      .then((g) => {
        if (!aktuell) return;
        const netz = g.find((x) => x.kennung?.art === "netz")?.pfad ?? null;
        const gemerktesNas = gemerkt<string | null>("scanNas", null);
        const nas = netz ?? (gemerktesNas && e.ziele.includes(gemerktesNas) ? gemerktesNas : null);
        if (netz) merken("scanNas", netz);
        setNasBasis(nas);
        setNasErreichbar(!!netz);
        setLokaleBasen(g.filter((x) => x.kennung && x.kennung.art !== "netz" && x.pfad !== nas).map((x) => x.pfad));
      })
      .catch(() => {});
    return () => {
      aktuell = false;
    };
  }, [e.ziele.join("|"), basenZaehler]);
  useEffect(() => {
    const t = setInterval(() => setBasenZaehler((n) => n + 1), 30_000);
    return () => clearInterval(t);
  }, []);

  // ---- Einlesen ----------------------------------------------------------------------------------------------
  const [zeilen, setZeilen] = useState<EinlesenZeile[]>([]);
  const [aktuell, setAktuell] = useState<string | null>(null);
  const [fortgang, setFortgang] = useState<Fortgang | null>(null);
  const aktuellRef = useRef<string | null>(null);
  useEffect(() => {
    const weg = aufFortschritt((f) => {
      const scan = aktuellRef.current;
      if (!scan) return;
      setFortgang((alt) => {
        const s: Fortgang = alt && alt.scan === scan ? { ...alt } : { scan, phase: "kopieren", bytes: 0, gesamt: 0, beginn: Date.now(), datei: null };
        if (f.phase === "kopieren") {
          if (f.meldung.art === "begonnen") s.gesamt = f.meldung.bytes;
          if (f.meldung.art === "bytes") s.bytes = f.meldung.gelesen;
          if (f.meldung.art === "datei") s.datei = f.meldung.pfad;
        } else if (f.phase === "pruefen") {
          if (s.phase !== "pruefen") s.beginn = Date.now();
          s.phase = "pruefen";
          if (f.pfad) s.datei = f.pfad;
        }
        return s;
      });
    });
    return () => {
      weg.then((f) => f());
    };
  }, []);

  function zeileSetzen(scan: string, z: Partial<EinlesenZeile>) {
    setZeilen((alt) => alt.map((x) => (x.scan === scan ? { ...x, ...z } : x)));
  }

  /** Liest die Scans nacheinander auf alle lokalen Ablagen ein; danach (wenn gewünscht) in die Upload-Liste. */
  async function einlesen(posten: EinlesenPosten[], wahl: { stufe: Stufe; danachHochladen: boolean; zurSeite?: string[] }) {
    if (aktuellRef.current || posten.length === 0) return;
    setZeilen(posten.map((p) => ({ scan: p.scan.ordner, zustand: "wartet" })));
    for (const b of lokaleBasen) await invoke("ablage_sicherstellen", { pfad: b, quelle: posten[0].scan.pfad }).catch(() => {});
    for (const p of posten) {
      const name = p.scan.ordner;
      aktuellRef.current = name;
      setAktuell(name);
      setFortgang({ scan: name, phase: "kopieren", bytes: 0, gesamt: p.scan.bytes, beginn: Date.now(), datei: null });
      zeileSetzen(name, { zustand: "laeuft" });
      try {
        const ziele = await scanziele(name, lokaleBasen, p.dreh);
        const staende = await zieleStand(p.scan.pfad, ziele);
        const zurSeite = ziele.filter((z) => wahl.zurSeite?.includes(z));
        const k = staende.findIndex((s, i) => s.art === "abweichend" && !zurSeite.includes(ziele[i]));
        if (k >= 0) {
          const s = staende[k];
          zeileSetzen(name, {
            zustand: "fehler",
            fehler: "Ordner existiert schon und passt nicht zu diesem Scan",
            konflikt: { ziel: ziele[k], grund: s.art === "abweichend" ? s.grund : "" },
          });
          continue;
        }
        const fortsetzen = ziele.filter((_, i) => staende[i]?.art === "unterbrochen" && !zurSeite.includes(ziele[i]));
        const r = await scanEinlesen(
          {
            quelle: p.scan.pfad,
            ziele,
            mitMd5: e.mitMd5,
            mindestKopien: e.mindestKopien,
            zweimalLesen: e.zweimalLesen,
            dreh: p.dreh,
            zurSeite,
            fortsetzen,
            projektAngaben: lauf.paProjekt
              ? { firma: lauf.paProjekt.firma ?? null, regie: lauf.paProjekt.regie ?? null, dop: lauf.paProjekt.dop ?? null }
              : null,
          },
          wahl.stufe,
        );
        zeileSetzen(name, { zustand: "fertig", ergebnis: r });
        // Auf das NAS, wenn es nicht schon geprüft dort liegt (z. B. im Studio direkt eingelesen).
        const nasGut = r.urteile.some((u, i) => u.abweichungen.length === 0 && !u.kopierfehler && r.kennungen[i]?.art === "netz");
        const lokal = r.urteile.find((u, i) => u.abweichungen.length === 0 && !u.kopierfehler && r.kennungen[i]?.art !== "netz");
        if (wahl.danachHochladen && !nasGut && lokal) hochladen(lokal.ordner, name, wahl.stufe, e.mindestKopien);
      } catch (err) {
        zeileSetzen(name, { zustand: "fehler", fehler: String(err) });
      }
    }
    aktuellRef.current = null;
    setAktuell(null);
    setFortgang(null);
  }

  /** Bricht das laufende Einlesen ab (wie bei einer Karte: neu geschriebene Ziele werden weggeräumt). */
  async function einlesenAbbrechen() {
    await kernAbbrechen().catch(() => {});
  }

  // ---- Upload ------------------------------------------------------------------------------------------------
  const [posten, setPosten] = useState<UploadPosten[]>(() =>
    gemerkt<UploadPosten[]>("scanUploads", [])
      // Nach einem Neustart: Offenes geht weiter, nur Erledigtes fällt weg.
      .filter((p) => p.zustand !== "fertig")
      .map((p) => ({ ...p, zustand: p.zustand === "angehalten" ? "angehalten" : "wartet", ergebnis: undefined })),
  );
  const postenRef = useRef(posten);
  postenRef.current = posten;
  useEffect(
    () =>
      merken(
        "scanUploads",
        posten.map(({ ergebnis: _, ...p }) => p),
      ),
    [posten],
  );
  const [hochFortgang, setHochFortgang] = useState<Fortgang | null>(null);
  const [hochladenLaeuft, setHochladenLaeuft] = useState(false);
  const laeuftRef = useRef(false);
  const angehaltenRef = useRef(false);
  const nasRef = useRef(nasBasis);
  nasRef.current = nasBasis;

  useEffect(() => {
    const weg = aufHochladen((f) =>
      setHochFortgang((alt) => {
        const neu = !alt || alt.scan !== f.scan || alt.phase !== f.phase;
        return {
          scan: f.scan,
          phase: f.phase,
          bytes: f.bytes,
          gesamt: f.gesamt,
          beginn: neu ? Date.now() : alt!.beginn,
          datei: f.datei ?? alt?.datei ?? null,
        };
      }),
    );
    return () => {
      weg.then((f) => f());
    };
  }, []);

  function postenSetzen(quelle: string, p: Partial<UploadPosten>) {
    setPosten((alt) => {
      const neu = alt.map((x) => (x.quelle === quelle ? { ...x, ...p } : x));
      postenRef.current = neu;
      return neu;
    });
  }

  /** Scan (Kopie auf der SSD) in die Upload-Liste; schon dort: wieder anstossen. */
  function hochladen(quelle: string, scan: string, stufe: Stufe, mindestKopien: number) {
    setPosten((alt) => {
      const da = alt.find((x) => x.quelle === quelle);
      const neu = da
        ? alt.map((x) =>
            x.quelle === quelle && x.zustand !== "laeuft"
              ? { ...x, zustand: "wartet" as const, stufe: hoeher(stufe, x.stufe), fehler: undefined, naechster: undefined }
              : x,
          )
        : [...alt, { quelle, scan, stufe, mindestKopien, zustand: "wartet" as const }];
      postenRef.current = neu;
      return neu;
    });
    setTimeout(weiter, 0);
  }

  async function weiter() {
    if (laeuftRef.current || !nasRef.current) return;
    const jetzt = Date.now();
    const p = postenRef.current.find(
      (x) => x.zustand === "wartet" || (x.zustand === "unterbrochen" && (x.naechster ?? 0) <= jetzt),
    );
    if (!p) return;
    laeuftRef.current = true;
    angehaltenRef.current = false;
    setHochladenLaeuft(true);
    postenSetzen(p.quelle, { zustand: "laeuft", fehler: undefined, naechster: undefined });
    try {
      const r = await scanHochladen(p.quelle, nasRef.current, p.stufe, p.mindestKopien);
      if (r.fertig) postenSetzen(p.quelle, { zustand: "fertig", ergebnis: r });
      else if (r.entfernt.length)
        // Falsch angekommene Dateien sind entfernt: gleich nochmals, nur sie werden neu übertragen.
        postenSetzen(p.quelle, {
          zustand: "unterbrochen",
          ergebnis: r,
          fehler: `${r.entfernt.length} Datei(en) kamen falsch an und werden neu übertragen`,
          naechster: Date.now(),
        });
      else postenSetzen(p.quelle, { zustand: "fehler", ergebnis: r, fehler: r.freigabe?.grund ?? "Prüfung fehlgeschlagen" });
    } catch (err) {
      const text = String(err);
      if (angehaltenRef.current) postenSetzen(p.quelle, { zustand: "angehalten", fehler: undefined });
      else if (/existiert schon|keine geprüfte Kopie|Drehstruktur|Zusammenfassung|derselben Platte/.test(text))
        postenSetzen(p.quelle, { zustand: "fehler", fehler: text });
      else postenSetzen(p.quelle, { zustand: "unterbrochen", fehler: text, naechster: Date.now() + WIEDER_MS });
    }
    laeuftRef.current = false;
    setHochladenLaeuft(false);
    setHochFortgang(null);
    setTimeout(weiter, 500);
  }

  // Wiederholen nach Netzfehlern und weitermachen, sobald das NAS wieder da ist (auch nach einem Neustart).
  useEffect(() => {
    const t = setInterval(weiter, 15_000);
    const start = setTimeout(weiter, 10_000);
    return () => {
      clearInterval(t);
      clearTimeout(start);
    };
  }, []);
  useEffect(() => {
    if (nasErreichbar) setTimeout(weiter, 0);
  }, [nasErreichbar]);

  async function hochladenAnhalten() {
    angehaltenRef.current = true;
    // Wartende bleiben stehen, bis jemand fortsetzt.
    setPosten((alt) => alt.map((x) => (x.zustand === "wartet" || x.zustand === "unterbrochen" ? { ...x, zustand: "angehalten" as const } : x)));
    await scanHochladenAbbrechen().catch(() => {});
  }
  function hochladenFortsetzen() {
    setPosten((alt) => {
      const neu = alt.map((x) =>
        x.zustand === "angehalten" || x.zustand === "unterbrochen" ? { ...x, zustand: "wartet" as const, naechster: undefined } : x,
      );
      postenRef.current = neu;
      return neu;
    });
    setTimeout(weiter, 0);
  }
  function erledigteEntfernen() {
    setPosten((alt) => alt.filter((x) => x.zustand !== "fertig"));
  }

  return {
    nasBasis,
    nasErreichbar,
    lokaleBasen,
    basenNeuLaden: () => setBasenZaehler((n) => n + 1),
    zeilen,
    aktuell,
    fortgang,
    einlesenLaeuft: aktuell !== null,
    einlesen,
    einlesenAbbrechen,
    zeilenLeeren: () => setZeilen([]),
    posten,
    hochFortgang,
    hochladenLaeuft,
    hochladen,
    hochladenAnhalten,
    hochladenFortsetzen,
    erledigteEntfernen,
  };
}

export type Scans = ReturnType<typeof useScansHalten>;
const Kontext = createContext<Scans | null>(null);

export function ScansGeben({ children }: { children: ReactNode }) {
  const s = useScansHalten();
  return <Kontext.Provider value={s}>{children}</Kontext.Provider>;
}

export function useScans() {
  const s = useContext(Kontext);
  if (!s) throw new Error("Scans fehlt");
  return s;
}

/** Titel eines Scans ohne den Zeitstempel der Kamera (`Restaurant_2026-10-16-134020` → `Restaurant`). */
export const scanTitel = (ordner: string | null | undefined) => (ordner ?? "").replace(/_\d{4}-\d{2}-\d{2}-\d{6}$/, "");
