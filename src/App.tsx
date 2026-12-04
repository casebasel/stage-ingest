// Gerüst: Kopfleiste mit den Seiten (Einlesen · Protokoll · Projekt · Scans · Prüfen · Einrichtung) und dem Stand der
// Verbindungen.
// Der laufende Vorgang liegt über den Seiten (lauf.tsx): ein Seitenwechsel unterbricht nie eine Kopie.
import { useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { message } from "@tauri-apps/plugin-dialog";
import { FolderKanban, HardDriveDownload, ListChecks, Moon, ScanLine, Settings, ShieldCheck, Sun, SunMoon } from "lucide-react";
import { anwenden, gemerkteWahl, type Wahl } from "./thema";
import { Aktualisierung, useAktualisierung } from "./Aktualisierung";
import { EinstellungenGeben, useEinstellungen } from "./einstellungen";
import { KontoGeben, useKonto, type AbgleichStand } from "./konto";
import { LaufGeben, useLauf } from "./lauf";
import { ScansGeben, scanTitel, useScans } from "./scans";
import { Status, zahl } from "./teile";
import { zellenKopierenEinrichten } from "./zwischenablage";
import { projektkante } from "./projektfarbe";
import { Einlesen } from "./seiten/Einlesen";
import { Protokoll } from "./seiten/Protokoll";
import { Projekt } from "./seiten/Projekt";
import { Pruefen } from "./seiten/Pruefen";
import { ScansSeite } from "./seiten/Scans";
import { Einrichtung } from "./seiten/Einrichtung";

type Seite = "einlesen" | "protokoll" | "projekt" | "scans" | "pruefen" | "einrichtung";

const SEITEN: { id: Seite; text: string; Zeichen: typeof Settings }[] = [
  { id: "einlesen", text: "Einlesen", Zeichen: HardDriveDownload },
  { id: "protokoll", text: "Protokoll", Zeichen: ListChecks },
  { id: "projekt", text: "Projekt", Zeichen: FolderKanban },
  { id: "scans", text: "Scans", Zeichen: ScanLine },
  { id: "pruefen", text: "Prüfen", Zeichen: ShieldCheck },
  { id: "einrichtung", text: "Einrichtung", Zeichen: Settings },
];

export function App() {
  return (
    <EinstellungenGeben>
      <KontoGeben>
        <LaufGeben>
          <ScansGeben>
            <Gerust />
          </ScansGeben>
        </LaufGeben>
      </KontoGeben>
    </EinstellungenGeben>
  );
}

const WAHLEN: { wahl: Wahl; wort: string; Zeichen: typeof Sun }[] = [
  { wahl: "auto", wort: "Automatisch", Zeichen: SunMoon },
  { wahl: "tag", wort: "Tag", Zeichen: Sun },
  { wahl: "nacht", wort: "Nacht", Zeichen: Moon },
];

function Gerust() {
  const [seite, setSeite] = useState<Seite>("einlesen");
  // „Fehlende Kopie erstellen“ aus dem Protokoll: die vorhandene Kopie unter „Prüfen“ vorwählen.
  const [kaskadeQuelle, setKaskadeQuelle] = useState<{ ordner: string } | null>(null);
  const [wahl, setWahl] = useState<Wahl>(gemerkteWahl);
  useEffect(() => anwenden(wahl), [wahl]);
  const { update, pflicht, version } = useAktualisierung();
  const lauf = useLauf();
  const scans = useScans();
  const konto = useKonto();
  const e = useEinstellungen();

  // Vorgänge aller Ingest-Rechner (Marlon, 17.10.2026: „alle Ingest-Apps synchron“): einmal je Start voll nachtragen,
  // nicht erst, wenn jemand das Protokoll öffnet (bis 0.1.63 kam sonst nichts in die Datenbank). Nie während einer Kopie.
  const vollAbgeglichen = useRef(false);
  useEffect(() => {
    if (vollAbgeglichen.current || !konto.darfSchreiben || lauf.laeuft || e.ziele.length === 0) return;
    const t = window.setTimeout(() => {
      vollAbgeglichen.current = true;
      invoke<AbgleichStand>("vorgaenge_abgleichen", { zugang: konto.zugang, basis: e.ziele, voll: true })
        .then((st) => konto.setAbgleich(st))
        .catch(() => (vollAbgeglichen.current = false));
    }, 20_000);
    return () => window.clearTimeout(t);
  }, [konto.darfSchreiben, konto.zugang, lauf.laeuft, e.ziele]);

  // Fenster schliessen ist gesperrt, solange kopiert oder hochgeladen wird (lib.rs): sagen, warum.
  const scansRef = useRef(scans);
  scansRef.current = scans;
  useEffect(() => {
    const weg = listen("ingest://schliessen-gesperrt", () => {
      const s = scansRef.current;
      const text = s.uploadAktiv && !s.einlesenLaeuft
        ? "Der Upload aufs NAS läuft. Auf der Seite Scans „Anhalten“, dann lässt sich die App schliessen; der Upload setzt beim nächsten Start an derselben Stelle fort."
        : "Es wird gerade kopiert und geprüft. Die App lässt sich danach schliessen; ein laufender Kopiervorgang wird nie unterbrochen.";
      message(text, { title: "Schliessen geht gerade nicht", kind: "info" }).catch(() => {});
    });
    return () => {
      weg.then((f) => f());
    };
  }, []);

  // Doppelklick auf eine Tabellenzelle kopiert ihren Wert; kurz anzeigen, was kopiert wurde.
  const [kopiert, setKopiert] = useState<string | null>(null);
  useEffect(() => {
    let t = 0;
    const ab = zellenKopierenEinrichten((text) => {
      window.clearTimeout(t);
      setKopiert(text);
      t = window.setTimeout(() => setKopiert(null), 1800);
    });
    return () => {
      ab();
      window.clearTimeout(t);
    };
  }, []);

  const jetzt = WAHLEN.find((w) => w.wahl === wahl)!;
  const weiter = WAHLEN[(WAHLEN.indexOf(jetzt) + 1) % WAHLEN.length];
  const anteil = lauf.stand.bytes > 0 ? (lauf.stand.gelesen / lauf.stand.bytes) * 100 : 0;
  const zurEinrichtung = () => setSeite("einrichtung");

  return (
    <div className="app">
      {kopiert !== null && (
        <div className="kopiert-hinweis" role="status" aria-live="polite">
          {kopiert ? (
            <>
              Kopiert: <span className="zahl">{kopiert}</span>
            </>
          ) : (
            "Kopieren fehlgeschlagen"
          )}
        </div>
      )}
      <header className="kopf">
        <div className="marke">
          <span className="marke-name">Stage Ingest</span>
          <span className="marke-version zahl">{version}</span>
        </div>
        <ProjektWahl />
        <nav className="seiten" aria-label="Seiten">
          {SEITEN.map(({ id, text, Zeichen }) => (
            <button key={id} className="seite" aria-current={seite === id ? "page" : undefined} onClick={() => setSeite(id)}>
              <Zeichen size={16} strokeWidth={1.75} aria-hidden />
              {text}
            </button>
          ))}
        </nav>
        <div className="kopf-stand">
          {scans.einlesenLaeuft && seite !== "einlesen" && (
            <button className="kopf-lauf" onClick={() => setSeite("einlesen")}>
              <Status ton="laeuft">Liest Scan ein · {scanTitel(scans.aktuell)}</Status>
            </button>
          )}
          {scans.uploadAktiv && seite !== "scans" && (
            <button className="kopf-lauf" onClick={() => setSeite("scans")}>
              <Status ton="laeuft">
                {scans.hochFortgang
                  ? `Lädt hoch ${scans.hochFortgang.gesamt ? zahl((scans.hochFortgang.bytes / scans.hochFortgang.gesamt) * 100, 0) : 0} % · ${scanTitel(scans.hochFortgang.scan)}`
                  : scans.pruefFortgang
                    ? `Prüft auf dem NAS ${scans.pruefFortgang.gesamt ? zahl((scans.pruefFortgang.bytes / scans.pruefFortgang.gesamt) * 100, 0) : 0} % · ${scanTitel(scans.pruefFortgang.scan)}`
                    : "Upload läuft"}
              </Status>
            </button>
          )}
          {!scans.uploadAktiv &&
            seite !== "scans" &&
            scans.posten.some((p) => p.zustand === "wartet" || p.zustand === "unterbrochen") && (
              <button className="kopf-lauf" onClick={() => setSeite("scans")}>
                <Status
                  ton={scans.nasVerbindet ? "laeuft" : "leise"}
                  title={!scans.nas ? "Kein NAS eingerichtet (Seite Scans)" : "NAS nicht verbunden; der Ingest verbindet sich selbst"}
                >
                  {scans.nasVerbindet ? "Verbindet mit dem NAS" : "Upload wartet"}
                </Status>
              </button>
            )}
          {lauf.laeuft && seite !== "einlesen" && lauf.phase !== "nachpruefen" && (
            <button className="kopf-lauf" onClick={() => setSeite("einlesen")}>
              <Status ton="laeuft">
                {lauf.phase === "kopieren" ? `Kopiert ${zahl(anteil, 0)} %` : "Liest zurück"} · {lauf.quelle?.name}
              </Status>
            </button>
          )}
          <button className="kopf-status" onClick={zurEinrichtung} title="Einrichtung öffnen">
            <Status
              ton={konto.verbindung === "verbunden" ? "ok" : konto.verbindung === "fehler" ? "fehler" : konto.verbindung === "verbindet" ? "laeuft" : "leise"}
            >
              Plate Assistant
            </Status>
          </button>
          {e.stageAdresse.trim() && (
            <button className="kopf-status" onClick={zurEinrichtung} title="Einrichtung öffnen">
              <Status ton={lauf.soll?.fehler ? "warn" : lauf.soll ? "ok" : "leise"}>Stage</Status>
            </button>
          )}
          {e.mindestKopien < 2 && (
            <button className="kopf-status" onClick={zurEinrichtung} title="Einrichtung öffnen">
              <Status ton="warn">Testschwelle: 1 Kopie</Status>
            </button>
          )}
          <button
            className="knopf-symbol"
            onClick={() => setWahl(weiter.wahl)}
            aria-label={`Darstellung: ${jetzt.wort}. Wechseln zu ${weiter.wort}`}
            title={`Darstellung: ${jetzt.wort}. Klick: ${weiter.wort}`}
          >
            <jetzt.Zeichen size={16} strokeWidth={1.75} />
          </button>
        </div>
      </header>
      {/* Nie ein Update während einer Kopie, auch nicht während eines Scans oder Uploads. */}
      <Aktualisierung update={update} pflicht={pflicht} laeuft={lauf.laeuft || scans.einlesenLaeuft || scans.uploadAktiv} />
      <div className="inhalt">
        {seite === "einlesen" && (
          <Einlesen pflicht={pflicht} zurEinrichtung={zurEinrichtung} zumProtokoll={() => setSeite("protokoll")} />
        )}
        {seite === "protokoll" && (
          <Protokoll
            kopieErgaenzen={(ordner) => {
              setKaskadeQuelle({ ordner });
              setSeite("pruefen");
            }}
          />
        )}
        {seite === "projekt" && <Projekt zurEinrichtung={zurEinrichtung} />}
        {seite === "scans" && <ScansSeite />}
        {seite === "pruefen" && <Pruefen vorschlag={kaskadeQuelle} />}
        {seite === "einrichtung" && <Einrichtung wahl={wahl} setWahl={setWahl} />}
      </div>
    </div>
  );
}

/** Projekt für alle Seiten (Einlesen, Projekt, Prüfen). Während eine Karte kopiert, gesperrt: die laufende Karte
 *  gehört zum Projekt, mit dem sie gestartet wurde. */
function ProjektWahl() {
  const lauf = useLauf();
  const scans = useScans();
  const konto = useKonto();
  const laeuft = lauf.laeuft || scans.einlesenLaeuft;
  const gesperrt = laeuft ? "Während eine Karte oder ein Scan kopiert, bleibt das Projekt gleich" : undefined;
  // Ohne Netz die gemerkten Projekte (fester Kurzname); nur wenn nie eines geladen wurde, freier Text.
  if (konto.verbindung !== "verbunden" && konto.projekte.length === 0)
    return (
      <label className="kopf-projekt" title={gesperrt}>
        <span className="unsichtbar">Projekt</span>
        <input
          value={lauf.projektText}
          placeholder="Projekt"
          disabled={laeuft}
          onChange={(ev) => {
            lauf.setProjektText(ev.target.value);
            lauf.setPaProjekt(null);
          }}
        />
      </label>
    );
  const aktuell = lauf.paProjekt?.id ?? "";
  return (
    <label className="kopf-projekt" title={gesperrt} style={projektkante(aktuell)}>
      <span className="unsichtbar">Projekt</span>
      <select
        value={aktuell}
        disabled={laeuft}
        onChange={(ev) => lauf.projektWaehlen(konto.projekte.find((x) => x.id === ev.target.value) ?? null)}
      >
        <option value="">Projekt wählen …</option>
        {konto.projekte
          .filter((x) => x.aktiv || x.id === aktuell)
          .map((x) => (
            <option key={x.id} value={x.id}>
              {x.name} ({x.kurzname})
            </option>
          ))}
        {konto.projekte.some((x) => !x.aktiv && x.id !== aktuell) && (
          <optgroup label="Abgeschlossen">
            {konto.projekte
              .filter((x) => !x.aktiv && x.id !== aktuell)
              .map((x) => (
                <option key={x.id} value={x.id}>
                  {x.name} ({x.kurzname})
                </option>
              ))}
          </optgroup>
        )}
      </select>
    </label>
  );
}
