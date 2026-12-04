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
  nasPruefen,
  nasSuchen,
  nasVerbinden,
  scanEinlesen,
  scanPruefen,
  scanUebertragen,
  scanHochladenAbbrechen,
  scanziele,
  zieleStand,
  zielGeraete,
  type Dreh,
  type NasAblage,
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
  /** `laeuft` = wird übertragen, `zuPruefen` = übertragen, wartet aufs Prüfen, `pruefen` = wird auf dem NAS geprüft. */
  zustand: "wartet" | "laeuft" | "zuPruefen" | "pruefen" | "fertig" | "unterbrochen" | "angehalten" | "fehler";
  ergebnis?: UploadErgebnis;
  fehler?: string;
  /** Unterbrochen (Netz weg): nächster Versuch ab dieser Zeit (ms). */
  naechster?: number;
};
export type Fortgang = { scan: string; phase: "kopieren" | "pruefen"; bytes: number; gesamt: number; beginn: number; datei: string | null };

/** Reihenfolge der Stufen auf der Ada: nie eine niedrigere bestellen. „slam“ bleibt nur lesbar (alte Merkdateien). */
const REIHENFOLGE: Stufe[] = ["import", "slam", "voll"];
/** Angeboten werden nur Import (LCC-Projekt anlegen, nicht rechnen) und Voll (rechnen); SLAM lässt sich in LCC nicht
 *  getrennt rechnen (Marlon 04.12.2026). */
export const STUFEN: Stufe[] = ["import", "voll"];
export const stufeIndex = (s: Stufe) => REIHENFOLGE.indexOf(s);
/** Gemerkte Wahl aus älteren Fassungen: „slam“ gilt als „voll“. */
export const angeboten = (s: Stufe): Stufe => (s === "slam" ? "voll" : s);
const hoeher = (a: Stufe, b: Stufe) => (stufeIndex(a) > stufeIndex(b) ? a : b);

/** Nach einem Netzfehler setzt der Upload so lange später von selbst fort. */
const WIEDER_MS = 60_000;

function useScansHalten() {
  const e = useEinstellungen();
  const lauf = useLauf();

  // Ablagen: lokale Platten fürs Einlesen, das NAS (Ablage auf einem Netzlaufwerk) als Upload-Ziel. Das NAS wird mit
  // seiner Adresse gemerkt: Ist es nicht verbunden (unterwegs, nach dem Aufwachen), verbindet sich der Ingest selbst,
  // sobald ein Upload wartet (Marlon 04.12.2026: „ohne weitere Klicks“). Gefunden wird es unter den Zielen oder auf
  // jedem eingehängten Netzlaufwerk mit einer Ablage (z. B. im Finder verbunden).
  const [nas, setNasRoh] = useState<NasAblage | null>(() => gemerkt<NasAblage | null>("scanNasAblage", null));
  const nasRef = useRef(nas);
  function setNas(n: NasAblage | null) {
    nasRef.current = n;
    setNasRoh(n);
    merken("scanNasAblage", n);
  }
  const [nasErreichbar, setNasErreichbarRoh] = useState(false);
  const erreichbarRef = useRef(false);
  const setNasErreichbar = (b: boolean) => {
    erreichbarRef.current = b;
    setNasErreichbarRoh(b);
  };
  const [nasVerbindet, setNasVerbindet] = useState(false);
  const [nasFehler, setNasFehler] = useState<string | null>(null);
  const letzterVersuch = useRef(0);
  const [lokaleBasen, setLokaleBasen] = useState<string[]>([]);
  const [basenZaehler, setBasenZaehler] = useState(0);
  useEffect(() => {
    let aktuell = true;
    zielGeraete(e.ziele)
      .then((g) => aktuell && setLokaleBasen(g.filter((x) => x.kennung && x.kennung.art !== "netz").map((x) => x.pfad)))
      .catch(() => {});
    nasSuchen(e.ziele)
      .then((liste) => {
        if (!aktuell) return;
        const g = nasRef.current;
        const treffer = g
          ? liste.find((x) => (g.id && x.id === g.id) || x.pfad === g.pfad)
          : (liste.find((x) => e.ziele.includes(x.pfad)) ?? liste[0]);
        if (treffer) {
          setNas({ ...treffer, adresse: treffer.adresse ?? g?.adresse ?? null });
          setNasErreichbar(true);
          setNasFehler(null);
        } else setNasErreichbar(false);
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
  const nasBasis = nas?.pfad ?? null;

  /** Verbindet das gemerkte NAS. `true`, wenn es danach erreichbar ist. */
  async function verbinden(): Promise<boolean> {
    const n = nasRef.current;
    if (!n?.adresse) return false;
    letzterVersuch.current = Date.now();
    setNasVerbindet(true);
    try {
      const pfad = await nasVerbinden(n.adresse, n.rest, n.id);
      setNas({ ...n, pfad });
      setNasErreichbar(true);
      setNasFehler(null);
      return true;
    } catch (err) {
      setNasFehler(String(err));
      return false;
    } finally {
      setNasVerbindet(false);
    }
  }

  /** NAS-Ablage von Hand wählen (Ordner auf einem verbundenen Netzlaufwerk). */
  async function nasWaehlen(pfad: string) {
    const n = await nasPruefen(pfad);
    setNas(n);
    setNasErreichbar(true);
    setNasFehler(null);
    setTimeout(weiter, 0);
  }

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
        // Immer in die Liste, auch wenn das NAS gerade fehlt: Der Upload wartet dann und beginnt von selbst.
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
  // Zwei Plätze (Marlon 04.12.2026): Einer überträgt, einer prüft auf dem NAS. Ist ein Scan übertragen, wird er geprüft,
  // während der nächste schon hochlädt. Fällt die Prüfung durch, kommt nur dieser Scan zurück in die Liste.
  const [posten, setPosten] = useState<UploadPosten[]>(() =>
    gemerkt<UploadPosten[]>("scanUploads", [])
      // Nach einem Neustart: Offenes geht weiter (die gemerkte Übertragung ist weg: nochmals übertragen, das schreibt
      // nichts neu), nur Erledigtes fällt weg.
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
  const [pruefFortgang, setPruefFortgang] = useState<Fortgang | null>(null);
  const [hochladenLaeuft, setHochladenLaeuft] = useState(false);
  const [pruefenLaeuft, setPruefenLaeuft] = useState(false);
  const laeuftRef = useRef(false);
  const pruefLaeuftRef = useRef(false);
  const angehaltenRef = useRef(false);

  useEffect(() => {
    const neu = (alt: Fortgang | null, f: { scan: string; phase: "kopieren" | "pruefen"; bytes: number; gesamt: number; datei: string | null }) => ({
      scan: f.scan,
      phase: f.phase,
      bytes: f.bytes,
      gesamt: f.gesamt,
      beginn: !alt || alt.scan !== f.scan ? Date.now() : alt.beginn,
      datei: f.datei ?? (alt?.scan === f.scan ? alt.datei : null),
    });
    const weg = aufHochladen((f) => {
      if (f.phase === "pruefen") setPruefFortgang((alt) => (pruefLaeuftRef.current ? neu(alt, f) : alt));
      else setHochFortgang((alt) => (laeuftRef.current ? neu(alt, f) : alt));
    });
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
            x.quelle === quelle && !["laeuft", "zuPruefen", "pruefen"].includes(x.zustand)
              ? { ...x, zustand: "wartet" as const, stufe: hoeher(stufe, x.stufe), fehler: undefined, naechster: undefined }
              : x,
          )
        : [...alt, { quelle, scan, stufe, mindestKopien, zustand: "wartet" as const }];
      postenRef.current = neu;
      return neu;
    });
    setTimeout(weiter, 0);
  }

  /** NAS bereit? Sonst selbst verbinden, höchstens alle 2 min. */
  async function nasBereit(): Promise<boolean> {
    if (!nasRef.current) return false;
    if (erreichbarRef.current) return true;
    if (Date.now() - letzterVersuch.current < 120_000) return false;
    return verbinden();
  }

  /** Meldung des Kerns → Netz weg? Dann beim nächsten Versuch zuerst neu verbinden. */
  const netzWeg = (text: string) =>
    /nicht erreichbar|No such file|Input\/output|Eingabe-\/Ausgabe|os error (5|6|53|64|67)\b/.test(text);
  const dauerhaft = (text: string) => /existiert schon|keine geprüfte Kopie|Drehstruktur|Zusammenfassung|derselben Platte/.test(text);

  /** Platz „Übertragen“: nimmt den nächsten wartenden Scan. */
  async function weiter() {
    if (laeuftRef.current) return;
    const jetzt = Date.now();
    const p = postenRef.current.find(
      (x) => x.zustand === "wartet" || (x.zustand === "unterbrochen" && (x.naechster ?? 0) <= jetzt),
    );
    if (!p) return;
    laeuftRef.current = true;
    if (!(await nasBereit())) {
      laeuftRef.current = false;
      return;
    }
    angehaltenRef.current = false;
    setHochladenLaeuft(true);
    postenSetzen(p.quelle, { zustand: "laeuft", fehler: undefined, naechster: undefined });
    try {
      await scanUebertragen(p.quelle, nasRef.current!.pfad);
      postenSetzen(p.quelle, { zustand: "zuPruefen" });
      setTimeout(pruefenWeiter, 0);
    } catch (err) {
      const text = String(err);
      if (angehaltenRef.current) postenSetzen(p.quelle, { zustand: "angehalten", fehler: undefined });
      else if (dauerhaft(text)) postenSetzen(p.quelle, { zustand: "fehler", fehler: text });
      else {
        if (netzWeg(text)) setNasErreichbar(false);
        postenSetzen(p.quelle, { zustand: "unterbrochen", fehler: text, naechster: Date.now() + WIEDER_MS });
      }
    }
    laeuftRef.current = false;
    setHochladenLaeuft(false);
    setHochFortgang(null);
    setTimeout(weiter, 500);
  }

  /** Platz „Prüfen“: liest den nächsten übertragenen Scan vom NAS zurück, schreibt Bericht und Merkdatei. */
  async function pruefenWeiter() {
    if (pruefLaeuftRef.current) return;
    const jetzt = Date.now();
    const p = postenRef.current.find((x) => x.zustand === "zuPruefen" && (x.naechster ?? 0) <= jetzt);
    if (!p) return;
    pruefLaeuftRef.current = true;
    if (!(await nasBereit())) {
      pruefLaeuftRef.current = false;
      return;
    }
    setPruefenLaeuft(true);
    postenSetzen(p.quelle, { zustand: "pruefen", fehler: undefined, naechster: undefined });
    try {
      const r = await scanPruefen(p.quelle, nasRef.current!.pfad, p.stufe, p.mindestKopien);
      if (r.fertig) postenSetzen(p.quelle, { zustand: "fertig", ergebnis: r });
      else if (r.entfernt.length)
        // Falsch angekommene Dateien sind entfernt: nochmals übertragen, nur sie werden neu geschrieben.
        postenSetzen(p.quelle, {
          zustand: "wartet",
          ergebnis: r,
          fehler: `${r.entfernt.length} Datei(en) kamen falsch an und werden neu übertragen`,
        });
      else postenSetzen(p.quelle, { zustand: "fehler", ergebnis: r, fehler: r.freigabe?.grund ?? "Prüfung fehlgeschlagen" });
    } catch (err) {
      const text = String(err);
      if (text.includes("Noch nicht übertragen")) postenSetzen(p.quelle, { zustand: "wartet" });
      else if (angehaltenRef.current) postenSetzen(p.quelle, { zustand: "angehalten", fehler: undefined });
      else if (dauerhaft(text)) postenSetzen(p.quelle, { zustand: "fehler", fehler: text });
      else {
        // Netz weg: nur das Prüfen wird wiederholt, die Übertragung bleibt gemerkt.
        if (netzWeg(text)) setNasErreichbar(false);
        postenSetzen(p.quelle, { zustand: "zuPruefen", fehler: text, naechster: Date.now() + WIEDER_MS });
      }
    }
    pruefLaeuftRef.current = false;
    setPruefenLaeuft(false);
    setPruefFortgang(null);
    setTimeout(pruefenWeiter, 500);
    setTimeout(weiter, 500);
  }

  // Wiederholen nach Netzfehlern und weitermachen, sobald das NAS wieder da ist (auch nach einem Neustart).
  useEffect(() => {
    const beide = () => {
      weiter();
      pruefenWeiter();
    };
    const t = setInterval(beide, 15_000);
    const start = setTimeout(beide, 10_000);
    return () => {
      clearInterval(t);
      clearTimeout(start);
    };
  }, []);
  useEffect(() => {
    if (nasErreichbar)
      setTimeout(() => {
        weiter();
        pruefenWeiter();
      }, 0);
  }, [nasErreichbar]);

  async function hochladenAnhalten() {
    angehaltenRef.current = true;
    // Wartende bleiben stehen, bis jemand fortsetzt.
    setPosten((alt) =>
      alt.map((x) =>
        ["wartet", "unterbrochen", "zuPruefen"].includes(x.zustand) ? { ...x, zustand: "angehalten" as const } : x,
      ),
    );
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
    nas,
    nasBasis,
    nasErreichbar,
    nasVerbindet,
    nasFehler,
    nasWaehlen,
    nasVerbinden: () => {
      letzterVersuch.current = 0;
      return verbinden().then((ok) => (ok && setTimeout(() => (weiter(), pruefenWeiter()), 0), ok));
    },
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
    pruefFortgang,
    hochladenLaeuft,
    pruefenLaeuft,
    /** Übertragen oder Prüfen läuft (Kopf, Update und Schliessen gesperrt). */
    uploadAktiv: hochladenLaeuft || pruefenLaeuft,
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
