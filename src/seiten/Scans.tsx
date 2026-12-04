// Scans der PortalCam (Marlon 04.12.2026). Auf der Seite Einlesen: die Kamera mit ihren Scans, je Scan ein Drehort
// (Vorschlag nach Datum), Einlesen auf die lokalen Platten, danach Upload aufs NAS im Hintergrund. Auf der Seite Scans:
// alle Scans der Ablagen mit Kopien, Freigabe, Ampel, Upload und dem Ergebnis der Ada; Nachbestellen von SLAM und voll.
import { useEffect, useMemo, useRef, useState } from "react";
import { ask, open } from "@tauri-apps/plugin-dialog";
import { openPath } from "@tauri-apps/plugin-opener";
import { CloudUpload, FileText, FolderOpen, Pause, Play, PlugZap, RefreshCw, ScanLine } from "lucide-react";
import {
  bytesText,
  scanBestellen,
  scansAufKamera,
  scansListe,
  type AdaErgebnis,
  type Ampel,
  type Dreh,
  type ScanAufKamera,
  type ScanEintrag,
  type ScanPruefung,
  type Stufe,
  type UploadStand,
} from "../kern";
import { gemerkt, merken, useEinstellungen } from "../einstellungen";
import { drehsVon, useKonto, type DrehKurz } from "../konto";
import { useLauf, type Quelle } from "../lauf";
import { STUFEN, angeboten, stufeIndex, useScans, type Fortgang, type UploadPosten } from "../scans";
import { Pfad, Status, dauerText, datumZeit, kurz, name, zahl, type Ton } from "../teile";

const STUFE_TEXT: Record<Stufe, string> = { import: "Import (LCC-Projekt, nicht rechnen)", slam: "Volle Berechnung", voll: "Volle Berechnung" };
const STUFE_KURZ: Record<Stufe, string> = { import: "Import", slam: "Voll", voll: "Voll" };
const AMPEL: Record<Ampel, { ton: Ton; wort: string }> = {
  gruen: { ton: "ok", wort: "grün" },
  gelb: { ton: "warn", wort: "gelb" },
  rot: { ton: "rot", wort: "rot" },
};

/** Ampel als Zeichen und Wort; die Befunde stehen darunter (gelb und rot) bzw. im Tooltip. */
function AmpelZeile({ p, voll = false }: { p: ScanPruefung; voll?: boolean }) {
  const a = AMPEL[p.ampel];
  const text = p.befunde.map((b) => b.text).join(" · ");
  return (
    <>
      <Status ton={a.ton} title={text || undefined}>
        Ampel {a.wort}
      </Status>
      {voll && p.befunde.length > 0 && <span className="unterzeile">{text}</span>}
    </>
  );
}

const OHNE = "ohne";

/** Laufwerk einer Ablage für Menschen: auf dem Mac der Name unter /Volumes, unter Windows der Buchstabe. */
export const laufwerkName = (pfad: string) => {
  const mac = pfad.match(/^\/Volumes\/([^/]+)/);
  if (mac) return mac[1];
  const win = pfad.match(/^([A-Za-z]:)/);
  return win ? win[1].toUpperCase() : name(pfad);
};

/** Drehort-Vorschlag nach Datum: genau ein Drehort an diesem Tag → dieser; keiner → ohne Drehort; mehrere → wählen. */
function vorschlag(datum: string, drehs: DrehKurz[]): string {
  const gleich = drehs.filter((d) => d.datum === datum);
  return gleich.length === 1 ? gleich[0].id : gleich.length === 0 ? OHNE : "";
}

/* ---------------------------------------------------------------------------------------------------------------- */
// Seite Einlesen, wenn die gewählte Quelle eine PortalCam ist.

export function PortalCamAuftrag({ quelle }: { quelle: Quelle }) {
  const lauf = useLauf();
  const konto = useKonto();
  const e = useEinstellungen();
  const s = useScans();
  const [liste, setListe] = useState<ScanAufKamera[] | null>(null);
  const [fehler, setFehler] = useState<string | null>(null);
  const [gewaehlt, setGewaehlt] = useState<Set<string>>(new Set());
  const [wahl, setWahl] = useState<Record<string, string>>({});
  const [zurSeite, setZurSeite] = useState<string[]>([]);
  const [danachHochladen, setDanachHochladen] = useState<boolean>(() => gemerkt("scanDanachHochladen", true));
  const [stufe, setStufe] = useState<Stufe>(() => angeboten(angeboten(gemerkt<Stufe>("scanStufe", "import"))));
  useEffect(() => merken("scanDanachHochladen", danachHochladen), [danachHochladen]);
  // Eingeschaltet: was schon auf der SSD liegt, gleich nachholen.
  useEffect(() => {
    if (danachHochladen && liste) fehlendeHochladen(s, liste);
  }, [danachHochladen]);
  useEffect(() => merken("scanStufe", stufe), [stufe]);

  const drehs = drehsVon(konto.drehs, lauf.paProjekt);
  const projekt = lauf.paProjekt?.name ?? lauf.projektText.trim();
  const kurzname = lauf.paProjekt?.kurzname ?? null;
  const basen = [...s.lokaleBasen, ...(s.nasBasis ? [s.nasBasis] : [])];

  const laden = () => {
    setFehler(null);
    scansAufKamera(quelle.pfad, basen)
      .then((l) => {
        setListe(l);
        // Neue Scans vorwählen, schon eingelesene nicht; Drehort nach Datum vorschlagen (nur wo noch nichts gewählt).
        setGewaehlt(new Set(l.filter((x) => x.kopien.length === 0).map((x) => x.ordner)));
        setWahl((w) => Object.fromEntries(l.map((x) => [x.ordner, w[x.ordner] ?? vorschlag(x.datum, drehs)])));
        // Schon auf der SSD, aber noch nicht auf dem NAS: ohne Klick in die Upload-Liste (Marlon 04.12.2026).
        if (danachHochladenRef.current) fehlendeHochladen(s, l);
      })
      .catch((err) => setFehler(String(err)));
  };
  const danachHochladenRef = useRef(danachHochladen);
  danachHochladenRef.current = danachHochladen;
  const vorher = useRef(s.einlesenLaeuft);
  useEffect(() => {
    // Nach dem Einlesen neu lesen (Stand der Kopien); nicht während es läuft.
    if (!s.einlesenLaeuft) laden();
    vorher.current = s.einlesenLaeuft;
  }, [quelle.pfad, basen.join("|"), s.einlesenLaeuft]);
  // Drehorte kommen später (Netz): Vorschlag nachholen, wo noch keiner steht.
  useEffect(() => {
    if (liste) setWahl((w) => Object.fromEntries(liste.map((x) => [x.ordner, w[x.ordner] || vorschlag(x.datum, drehs)])));
  }, [drehs.map((d) => d.id).join("|")]);

  function drehVon(scan: ScanAufKamera): Dreh | null {
    const w = wahl[scan.ordner];
    if (!projekt || !w) return null;
    if (w === OHNE) return { projekt, kurzname, datum: scan.datum, name: "Ohne Drehort", ortKurzname: "OHNE_DREHORT" };
    const d = drehs.find((x) => x.id === w);
    return d ? { projekt, kurzname, datum: d.datum, name: d.name, ortKurzname: d.kurzname ?? null } : null;
  }
  /** Drehordner des Scans (Projekt steht oben, der Scanordner heisst wie auf der Kamera). */
  const ordnerVon = (scan: ScanAufKamera) => {
    const d = drehVon(scan);
    return d ? `${d.kurzname ?? kurz(d.projekt)}/${d.datum}_${d.ortKurzname || d.name}/11_SCAN` : null;
  };

  const auswahl = (liste ?? []).filter((x) => gewaehlt.has(x.ordner));
  const ohneDrehort = auswahl.filter((x) => !drehVon(x));
  const bytes = auswahl.reduce((n, x) => n + x.bytes, 0);
  const gesperrtWeil = !projekt
    ? "Oben links ein Projekt wählen."
    : s.lokaleBasen.length === 0
      ? "Mindestens eine lokale Platte als Ziel hinzufügen (z. B. die externe SSD)."
      : auswahl.length === 0
        ? "Mindestens einen Scan auswählen."
        : ohneDrehort.length
          ? `Drehort wählen für ${ohneDrehort.map((x) => x.titel || x.ordner).join(", ")}.`
          : lauf.laeuft
            ? "Es kopiert gerade eine Karte."
            : null;

  function starten() {
    const posten = auswahl.map((scan) => ({ scan, dreh: drehVon(scan)! }));
    s.einlesen(posten, { stufe, danachHochladen, zurSeite });
  }

  const zeileVon = (ordner: string) => s.zeilen.find((z) => z.scan === ordner);

  return (
    <div className="auftrag">
      <section className="block" aria-labelledby="t-kamera">
        <div className="block-kopf">
          <h2 id="t-kamera">PortalCam</h2>
        </div>
        <div className="karte">
          <ScanLine size={28} strokeWidth={1.5} aria-hidden className="karte-zeichen" />
          <div className="karte-text">
            <span className="karte-name">{quelle.name}</span>
            <span className="karte-info">
              Gaussian-Splat-Scanner · {liste ? `${liste.length} ${liste.length === 1 ? "Scan" : "Scans"}` : "liest …"} ·{" "}
              <Pfad pfad={quelle.pfad} />
            </span>
          </div>
          <button className="knopf" onClick={() => lauf.quelleWaehlen(null)} disabled={s.einlesenLaeuft}>
            Andere Karte
          </button>
        </div>
      </section>

      {s.einlesenLaeuft && s.fortgang && <EinlesenFortgang f={s.fortgang} />}

      <section className="block" aria-labelledby="t-scans">
        <div className="block-kopf">
          <h2 id="t-scans">Scans</h2>
          {liste && <span className="leise">Jeder Scan kommt einzeln in einen Drehordner (11_SCAN); vorgeschlagen ist der Drehort am Tag des Scans.</span>}
        </div>
        {fehler && (
          <p className="leer-zeile">
            <Status ton="fehler">Scans nicht lesbar: {fehler}</Status>
          </p>
        )}
        {liste && liste.length === 0 && <p className="leer-zeile">Auf der Kamera liegt kein Scan (Ordner model/).</p>}
        {liste && liste.length > 0 && (
          <table className="tabelle">
            <thead>
              <tr>
                <th className="spalte-nr">
                  <span className="unsichtbar">Auswahl</span>
                </th>
                <th>Scan</th>
                <th>Aufgenommen</th>
                <th className="rechts">Grösse</th>
                <th>Drehort</th>
                <th>Stand</th>
              </tr>
            </thead>
            <tbody>
              {liste.map((x) => {
                const z = zeileVon(x.ordner);
                const gleich = drehs.filter((d) => d.datum === x.datum);
                const andere = drehs.filter((d) => d.datum !== x.datum);
                const ordner = ordnerVon(x);
                const best = x.kopien.map((k) => k.zusammenfassung).find((zf) => zf?.freigegeben) ?? x.kopien.find((k) => k.zusammenfassung)?.zusammenfassung;
                return (
                  <tr key={x.ordner}>
                    <td className="spalte-nr">
                      <input
                        type="checkbox"
                        aria-label={`${x.ordner} einlesen`}
                        checked={gewaehlt.has(x.ordner)}
                        disabled={s.einlesenLaeuft}
                        onChange={(ev) => {
                          const n = new Set(gewaehlt);
                          if (ev.target.checked) n.add(x.ordner);
                          else n.delete(x.ordner);
                          setGewaehlt(n);
                        }}
                      />
                    </td>
                    <td title={x.ordner}>{x.titel || x.ordner}</td>
                    <td className="zahl">
                      {x.datum.split("-").reverse().join(".")} {x.zeit.slice(0, 5)}
                    </td>
                    <td className="rechts zahl">{bytesText(x.bytes)}</td>
                    <td>
                      <select
                        aria-label={`Drehort für ${x.ordner}`}
                        value={wahl[x.ordner] ?? ""}
                        disabled={s.einlesenLaeuft}
                        onChange={(ev) => setWahl({ ...wahl, [x.ordner]: ev.target.value })}
                      >
                        {!wahl[x.ordner] && <option value="">Drehort wählen …</option>}
                        {gleich.length > 0 && (
                          <optgroup label={`Am ${x.datum.split("-").reverse().join(".")}`}>
                            {gleich.map((d) => (
                              <option key={d.id} value={d.id}>
                                {d.name}
                              </option>
                            ))}
                          </optgroup>
                        )}
                        <option value={OHNE}>Ohne Drehort ({x.datum}_OHNE_DREHORT)</option>
                        {andere.length > 0 && (
                          <optgroup label="Andere Tage">
                            {andere.map((d) => (
                              <option key={d.id} value={d.id}>
                                {d.datum} · {d.name}
                              </option>
                            ))}
                          </optgroup>
                        )}
                      </select>
                      {ordner && (
                        <span className="unterzeile zahl ohne-umbruch" title={`${ordner}/${x.ordner}`}>
                          {ordner}
                        </span>
                      )}
                    </td>
                    <td>
                      {z?.zustand !== "laeuft" && s.posten.some((p) => p.scan === x.ordner) ? (
                        <>
                          <PostenStand p={s.posten.find((p) => p.scan === x.ordner)!} />
                          {(z?.ergebnis?.pruefung ?? best?.pruefung) && (
                            <span className="unterzeile">
                              <AmpelZeile p={(z?.ergebnis?.pruefung ?? best?.pruefung)!} />
                            </span>
                          )}
                        </>
                      ) : z ? (
                        <EinlesenStand z={z} zurSeite={(ziel) => setZurSeite([...zurSeite, ziel])} />
                      ) : best ? (
                        <>
                          <Status ton={best.freigegeben ? "ok" : "warn"}>
                            {best.freigegeben
                              ? "Sicher zum Löschen auf der Kamera"
                              : `Eingelesen · ${best.unabhaengigeKopien} von ${best.mindestKopien} Kopien`}
                          </Status>
                          <span className="unterzeile">
                            <AmpelZeile p={best.pruefung} />
                          </span>
                        </>
                      ) : x.kopien.length ? (
                        <Status ton="leise">Kopie ohne Zusammenfassung</Status>
                      ) : (
                        <Status ton="leise">Noch nicht eingelesen</Status>
                      )}
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        )}
      </section>

      {s.posten.length > 0 || s.uploadAktiv ? <UploadBlock /> : null}

      <section className="block" aria-labelledby="t-scan-ziele">
        <div className="block-kopf">
          <h2 id="t-scan-ziele">Ziele</h2>
          <span className="leise">
            Freigabe ab {e.mindestKopien} {e.mindestKopien === 1 ? "Kopie" : "Kopien"}: jede lokale Platte zählt eine, das NAS eine.
          </span>
        </div>
        <table className="tabelle">
          <tbody>
            {s.lokaleBasen.map((b) => (
              <tr key={b}>
                <td className="zelle-pfad">
                  {laufwerkName(b)}
                  <span className="unterzeile">
                    <Pfad pfad={b} />
                  </span>
                </td>
                <td>
                  <Status ton="ok">Einlesen von der Kamera</Status>
                </td>
              </tr>
            ))}
            <NasZeile />
            {s.lokaleBasen.length === 0 && (
              <tr>
                <td colSpan={2}>
                  <Status ton="warn">Keine lokale Platte verbunden: unter Einlesen einer Karte „Ziel hinzufügen“ (z. B. die externe SSD).</Status>
                </td>
              </tr>
            )}
          </tbody>
        </table>
        <div className="dreh">
          <label className="schalter-zeile">
            <input
              type="checkbox"
              role="switch"
              checked={danachHochladen}
              onChange={(ev) => setDanachHochladen(ev.target.checked)}
            />
            <span>Danach automatisch aufs NAS hochladen</span>
          </label>
          <label className="eingabe-gruppe">
            <span>Auf der Ada</span>
            <select value={stufe} onChange={(ev) => setStufe(ev.target.value as Stufe)}>
              {STUFEN.map((x) => (
                <option key={x} value={x}>
                  {STUFE_TEXT[x]}
                </option>
              ))}
            </select>
          </label>
        </div>
        <p className="ablage">
          Import: Die Ada prüft den Scan und legt ihn in LCC Studio als Projekt an (beste Qualität, Warteliste), ohne zu rechnen. Volle
          Berechnung: rechnet nacheinander und legt den Export im Projekt unter 10_SCANS ab. Beides nur bei ruhiger Stage (kein nDisplay,
          kein Dreh); nachbestellen geht auf der Seite Scans.
        </p>
      </section>

      <div className="startleiste">
        <div className="startleiste-befunde">
          {gesperrtWeil ? (
            <span className="leise">{gesperrtWeil}</span>
          ) : (
            <span className="leise">
              {auswahl.length} {auswahl.length === 1 ? "Scan" : "Scans"} · {bytesText(bytes)} · einmal lesen, an{" "}
              {s.lokaleBasen.length === 1 ? laufwerkName(s.lokaleBasen[0]) : `${s.lokaleBasen.length} Platten`} schreiben, ohne Cache zurücklesen, dann
              die Ampel.
            </span>
          )}
        </div>
        {s.einlesenLaeuft ? (
          <button
            className="knopf"
            onClick={async () => {
              const ja = await ask("Einlesen abbrechen? Der laufende Scan wird nicht fertig kopiert; was schon geprüft ist, bleibt.", {
                title: "Abbrechen",
                kind: "warning",
                okLabel: "Abbrechen",
                cancelLabel: "Weiter einlesen",
              });
              if (ja) s.einlesenAbbrechen();
            }}
          >
            Abbrechen
          </button>
        ) : (
          <button className="knopf knopf-haupt knopf-gross" disabled={!!gesperrtWeil} onClick={starten}>
            <ScanLine size={18} strokeWidth={1.75} aria-hidden />
            {auswahl.length === 1 ? "Scan einlesen" : `${auswahl.length} Scans einlesen`}
          </button>
        )}
      </div>
    </div>
  );
}

function EinlesenStand({ z, zurSeite }: { z: import("../scans").EinlesenZeile; zurSeite: (ziel: string) => void }) {
  if (z.zustand === "wartet") return <Status ton="leise">Wartet</Status>;
  if (z.zustand === "laeuft") return <Status ton="laeuft">Liest ein …</Status>;
  if (z.zustand === "fehler")
    return (
      <>
        <Status ton="fehler">{z.fehler}</Status>
        {z.konflikt && (
          <span className="unterzeile">
            <span className="leise">{z.konflikt.grund}</span>{" "}
            <button className="knopf knopf-klein" onClick={() => zurSeite(z.konflikt!.ziel)}>
              Zur Seite legen und neu kopieren
            </button>
          </span>
        )}
      </>
    );
  const r = z.ergebnis!;
  const bericht = r.berichte.find((b): b is { Ok: string } => "Ok" in b)?.Ok;
  return (
    <>
      <Status ton={r.freigabe.sicher ? "ok" : r.pruefung.ampel === "rot" ? "rot" : "warn"}>
        {r.freigabe.sicher
          ? "Sicher zum Löschen auf der Kamera"
          : r.pruefung.ampel === "rot"
            ? "Nicht freigegeben · Scan auf der Kamera lassen"
            : `Geprüft · ${r.freigabe.unabhaengige_kopien} von ${r.freigabe.mindest_kopien} Kopien`}
      </Status>
      <span className="unterzeile">
        <AmpelZeile p={r.pruefung} />
      </span>
      {r.pruefung.befunde.length > 0 && <span className="unterzeile">{r.pruefung.befunde.map((b) => b.text).join(" · ")}</span>}
      {bericht && (
        <span className="unterzeile">
          <button className="verweis" onClick={() => openPath(bericht).catch(() => {})}>
            <FileText size={12} strokeWidth={2} aria-hidden /> Bericht
          </button>
        </span>
      )}
    </>
  );
}

function EinlesenFortgang({ f }: { f: Fortgang }) {
  const [, setTakt] = useState(0);
  useEffect(() => {
    const t = setInterval(() => setTakt((n) => n + 1), 1000);
    return () => clearInterval(t);
  }, []);
  const anteil = f.gesamt > 0 ? Math.min(1, f.bytes / f.gesamt) : 0;
  const sek = Math.max(1, (Date.now() - f.beginn) / 1000);
  const tempo = f.bytes / sek;
  return (
    <div className="gesamt" role="status">
      <strong>
        {f.phase === "kopieren" ? "Kopiert" : "Liest zurück (ohne Cache)"} · <span className="zahl">{f.scan}</span>
      </strong>
      {f.phase === "kopieren" ? (
        <>
          <div className="balken" role="progressbar" aria-valuenow={Math.round(anteil * 100)} aria-valuemin={0} aria-valuemax={100}>
            <div style={{ transform: `scaleX(${anteil.toFixed(4)})` }} />
          </div>
          <dl className="werte">
            <div>
              <dt>Fortschritt</dt>
              <dd className="zahl">{zahl(anteil * 100)} %</dd>
            </div>
            <div>
              <dt>Kopiert</dt>
              <dd className="zahl">
                {bytesText(f.bytes)} von {bytesText(f.gesamt)}
              </dd>
            </div>
            <div>
              <dt>Tempo</dt>
              <dd className="zahl">{bytesText(tempo)}/s</dd>
            </div>
            <div>
              <dt>Rest</dt>
              <dd className="zahl">{tempo > 0 ? dauerText((f.gesamt - f.bytes) / tempo) : "–"}</dd>
            </div>
          </dl>
        </>
      ) : (
        <span className="leise">
          Kamera nicht abziehen. Seit {dauerText(sek)}
          {f.datei ? ` · zuletzt ${name(f.datei)}` : ""}
        </span>
      )}
    </div>
  );
}

/* ---------------------------------------------------------------------------------------------------------------- */
// Seite Scans

const uploadText = (u: UploadStand | null, nasDa: boolean): { ton: Ton; text: string } =>
  !u
    ? nasDa
      ? { ton: "leise", text: "Nicht auf dem NAS" }
      : { ton: "leise", text: "NAS nicht verbunden" }
    : u.art === "fertig"
      ? { ton: "ok", text: "Auf dem NAS, geprüft" }
      : u.art === "neu"
        ? { ton: "leise", text: "Nicht auf dem NAS" }
        : u.art === "unterbrochen"
          ? { ton: "warn", text: `Unterbrochen · ${u.bytesGesamt ? zahl((u.bytesVorhanden / u.bytesGesamt) * 100, 0) : 0} % übertragen` }
          : { ton: "fehler", text: `Auf dem NAS liegt ein anderer Ordner: ${u.grund}` };

function adaText(x: ScanEintrag): { ton: Ton; text: string; titel?: string } {
  if (!x.auftrag) return { ton: "leise", text: x.kopien.some((k) => k.netz) ? "Nicht bestellt" : "Nach dem Upload" };
  const st = STUFE_KURZ[x.auftrag.stufe];
  const e: AdaErgebnis | null = x.ergebnis && "Ok" in x.ergebnis ? x.ergebnis.Ok : null;
  if (x.ergebnis && "Err" in x.ergebnis) return { ton: "fehler", text: "Ergebnis der Ada nicht lesbar", titel: x.ergebnis.Err };
  if (!e || !x.ergebnisAktuell) {
    const h = (Date.now() - new Date(x.auftrag.erstellt).getTime()) / 3_600_000;
    const seit = h >= 1 ? ` · seit ${zahl(h, 0)} h` : "";
    return {
      ton: "leise",
      text: `Wartet auf die Ada · ${st}, bestellt ${datumZeit(x.auftrag.erstellt)}${seit}`,
      titel: "Merkdatei liegt auf dem NAS. Die Ada holt den Scan, sobald sie an ist und die Stage ruhig ist; dann erscheint hier ihr Ergebnis.",
    };
  }
  const befunde = e.befunde.map((b) => b.text).join(" · ") || undefined;
  if (e.zustand === "laeuft") return { ton: "laeuft", text: `Ada prüft · ${st}` };
  if (e.zustand === "pausiert") return { ton: "leise", text: `Ada wartet auf ruhige Stage · ${st}` };
  if (e.zustand === "wartet") return { ton: "leise", text: `Ada hat ihn vorgemerkt · ${st}` };
  if (e.zustand === "fehler") return { ton: "fehler", text: `Fehler auf der Ada · ${st}`, titel: befunde };
  if (e.zustand === "fertig") {
    const aus = e.ausgabe ? ` · Export im Projekt: ${e.ausgabe}` : "";
    if (e.ampel === "gruen") return { ton: "ok", text: `Ada: grün · ${st}${aus}`, titel: befunde };
    if (e.ampel === "gelb") return { ton: "warn", text: `Ada: gelb · ${st}${aus}`, titel: befunde };
    if (e.ampel === "rot") return { ton: "rot", text: `Ada: rot · ${st}`, titel: befunde };
    if (e.ampel === "ungetestet") return { ton: "leise", text: `Ada: LCC-Version ungetestet · ${st}`, titel: e.lccVersion ?? undefined };
  }
  return { ton: "leise", text: "Stand der Ada unbekannt" };
}

export function ScansSeite() {
  const s = useScans();
  const [liste, setListe] = useState<ScanEintrag[] | null>(null);
  const [laedt, setLaedt] = useState(false);
  const [meldung, setMeldung] = useState<string | null>(null);
  const basen = useMemo(() => s.lokaleBasen, [s.lokaleBasen.join("|")]);

  // Liest alle Drehordner der Ablagen (übers Netz auch das NAS): nie zwei Mal gleichzeitig.
  const liest = useRef(false);
  const laden = () => {
    if (liest.current) return;
    liest.current = true;
    setLaedt(true);
    scansListe(basen, s.nasBasis)
      .then((l) => {
        setListe(l);
        setMeldung(null);
        // Auf der SSD, nicht auf dem NAS: ohne Klick in die Upload-Liste (wie nach dem Einlesen).
        if (gemerkt("scanDanachHochladen", true))
          for (const x of l) {
            const lokal = x.kopien.find((k) => !k.netz);
            if (!lokal || x.kopien.some((k) => k.netz) || s.posten.some((p) => p.scan === x.scan)) continue;
            s.hochladen(lokal.pfad, x.scan, angeboten(gemerkt<Stufe>("scanStufe", "import")), x.zusammenfassung?.mindestKopien ?? 2);
          }
      })
      .catch((err) => setMeldung(String(err)))
      .finally(() => {
        liest.current = false;
        setLaedt(false);
      });
  };
  useEffect(laden, [basen.join("|"), s.nasBasis, s.nasErreichbar]);
  // Stand der Ada und des Uploads nachführen (liest Merk- und Ergebnisdateien auf dem NAS).
  useEffect(() => {
    const t = setInterval(laden, 60_000);
    return () => clearInterval(t);
  }, [basen.join("|"), s.nasBasis]);
  const fertigVorher = useRef(0);
  const fertig = s.posten.filter((p) => p.zustand === "fertig").length;
  useEffect(() => {
    if (fertig !== fertigVorher.current) laden();
    fertigVorher.current = fertig;
  }, [fertig]);

  async function bestellen(x: ScanEintrag, stufe: Stufe) {
    const nas = x.kopien.find((k) => k.netz);
    if (!nas) return;
    setMeldung(null);
    try {
      await scanBestellen(nas.pfad, stufe);
      laden();
    } catch (err) {
      setMeldung(String(err));
    }
  }

  return (
    <div className="pruefen">
      <UploadBlock />
      <section className="block" aria-labelledby="t-alle-scans">
        <div className="block-kopf">
          <h2 id="t-alle-scans">Scans</h2>
          <span className="leise">auf {basen.length + (s.nasBasis ? 1 : 0)} Ablagen</span>
          <button className="knopf knopf-klein" onClick={laden} disabled={laedt}>
            <RefreshCw size={14} strokeWidth={2} aria-hidden /> {laedt ? "Liest …" : "Neu lesen"}
          </button>
        </div>
        {meldung && (
          <p className="leer-zeile">
            <Status ton="fehler">{meldung}</Status>
          </p>
        )}
        {liste && liste.length === 0 && (
          <p className="leer-zeile">Noch kein Scan auf den Ablagen. PortalCam anschliessen und unter Einlesen wählen.</p>
        )}
        {liste && liste.length > 0 && (
          <table className="tabelle">
            <thead>
              <tr>
                <th>Scan</th>
                <th>Drehordner</th>
                <th>Kopien</th>
                <th>Ampel</th>
                <th>NAS</th>
                <th>Ada</th>
                <th className="spalte-aktion">
                  <span className="unsichtbar">Aktion</span>
                </th>
              </tr>
            </thead>
            <tbody>
              {liste.map((x) => {
                const z = x.zusammenfassung;
                const lokal = x.kopien.find((k) => !k.netz);
                const nas = x.kopien.find((k) => k.netz);
                const u = uploadText(x.upload, s.nasErreichbar);
                const a = adaText(x);
                const posten = s.posten.find((p) => p.scan === x.scan);
                const kannHoch = !!lokal && !!s.nasBasis && x.upload?.art !== "fertig" && x.upload?.art !== "abweichend";
                const hoeher = x.auftrag ? STUFEN.filter((st) => stufeIndex(st) > stufeIndex(x.auftrag!.stufe)) : [];
                return (
                  <tr key={x.pfad}>
                    <td>
                      {x.titel}
                      <span className="unterzeile zahl">
                        {x.datum.split("-").reverse().join(".")} {x.zeit.slice(0, 5)}
                      </span>
                    </td>
                    <td>
                      <span className="zahl ohne-umbruch">{x.drehordner}</span>
                      <span className="unterzeile zahl">{x.projekt}</span>
                    </td>
                    <td>
                      {z ? (
                        <Status ton={z.freigegeben ? "ok" : "warn"}>
                          {z.freigegeben ? "Sicher zum Löschen auf der Kamera" : `${z.unabhaengigeKopien} von ${z.mindestKopien} Kopien`}
                        </Status>
                      ) : (
                        <Status ton="leise">Stand unbekannt</Status>
                      )}
                      <span className="unterzeile">{x.kopien.map((k) => (k.netz ? "NAS" : laufwerkName(k.basis))).join(" · ")}</span>
                    </td>
                    <td className="spalte-ampel">
                      {z ? <AmpelZeile p={z.pruefung} voll={z.pruefung.ampel !== "gruen"} /> : <Status ton="leise">unbekannt</Status>}
                    </td>
                    <td>
                      {posten && posten.zustand !== "fertig" ? <PostenStand p={posten} /> : <Status ton={u.ton}>{u.text}</Status>}
                    </td>
                    <td>
                      <Status ton={a.ton} title={a.titel}>
                        {a.text}
                      </Status>
                      {nas && hoeher.length > 0 && (
                        <span className="unterzeile">
                          {hoeher.map((st) => (
                            <button key={st} className="knopf knopf-klein" onClick={() => bestellen(x, st)}>
                              {st === "voll" ? "Volle Berechnung bestellen" : `${STUFE_KURZ[st]} bestellen`}
                            </button>
                          ))}
                        </span>
                      )}
                    </td>
                    <td className="spalte-aktion">
                      <OrdnerZeigen pfad={(nas ?? lokal)?.pfad} />
                      {kannHoch && (!posten || posten.zustand === "fertig" || posten.zustand === "fehler") && (
                        <button
                          className="knopf knopf-klein"
                          onClick={() => s.hochladen(lokal!.pfad, x.scan, x.auftrag?.stufe ?? "import", z?.mindestKopien ?? 2)}
                        >
                          <CloudUpload size={14} strokeWidth={2} aria-hidden /> {x.upload?.art === "unterbrochen" ? "Fortsetzen" : "Hochladen"}
                        </button>
                      )}
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        )}
      </section>
    </div>
  );
}

function PostenStand({ p }: { p: UploadPosten }) {
  const s = useScans();
  const [, setTakt] = useState(0);
  useEffect(() => {
    if (p.zustand !== "unterbrochen" && p.zustand !== "zuPruefen") return;
    const t = setInterval(() => setTakt((n) => n + 1), 1000);
    return () => clearInterval(t);
  }, [p.zustand]);
  const prozent = (f: Fortgang | null) => (f && f.gesamt ? ` · ${zahl((f.bytes / f.gesamt) * 100, 0)} %` : "");
  if (p.zustand === "laeuft")
    return <Status ton="laeuft">Lädt hoch{prozent(s.hochFortgang?.scan === p.scan ? s.hochFortgang : null)}</Status>;
  if (p.zustand === "pruefen")
    return <Status ton="laeuft">Prüft auf dem NAS{prozent(s.pruefFortgang?.scan === p.scan ? s.pruefFortgang : null)}</Status>;
  if (p.zustand === "zuPruefen") {
    const rest = p.naechster ? Math.max(0, Math.round((p.naechster - Date.now()) / 1000)) : 0;
    return rest > 0 ? (
      <Status ton="warn" title={p.fehler}>
        Prüfung unterbrochen · nächster Versuch in {rest} s
      </Status>
    ) : (
      <Status ton="leise">Hochgeladen · Prüfung als Nächstes</Status>
    );
  }
  if (p.zustand === "wartet")
    return !s.nas ? (
      <Status ton="warn">Upload wartet: kein NAS eingerichtet</Status>
    ) : s.nasVerbindet ? (
      <Status ton="laeuft">Verbindet mit dem NAS …</Status>
    ) : !s.nasErreichbar ? (
      <Status ton="leise" title={s.nasFehler ?? undefined}>
        Upload wartet auf das NAS
      </Status>
    ) : (
      <Status ton="leise">Upload als Nächstes</Status>
    );
  if (p.zustand === "angehalten") return <Status ton="leise">Angehalten</Status>;
  if (p.zustand === "unterbrochen") {
    const rest = p.naechster ? Math.max(0, Math.round((p.naechster - Date.now()) / 1000)) : 0;
    return (
      <Status ton="warn" title={p.fehler}>
        Unterbrochen · {s.nasErreichbar ? `nächster Versuch in ${rest} s` : "wartet auf das NAS"}
      </Status>
    );
  }
  if (p.zustand === "fehler")
    return (
      <Status ton="fehler" title={p.fehler}>
        Upload gescheitert
      </Status>
    );
  const a = p.ergebnis?.auftrag;
  return (
    <>
      <Status ton="ok">Auf dem NAS, geprüft</Status>
      {p.ergebnis?.ziel && (
        <span className="unterzeile">
          <OrdnerZeigen pfad={p.ergebnis.ziel} text />
        </span>
      )}
      <span className="unterzeile">
        <Status ton="leise" title="Die Ada holt den Scan, sobald sie an ist und die Stage ruhig ist. Ihr Ergebnis steht auf der Seite Scans.">
          {a ? `Für die Ada vorgemerkt (${STUFE_KURZ[a.stufe]}) · wartet auf die Ada` : "Für die Ada vorgemerkt · Stand auf der Seite Scans"}
        </Status>
      </span>
    </>
  );
}

/** Öffnet den Scanordner im Finder bzw. Explorer (Marlon 04.12.2026: Scans bleiben auf F:, aber gut auffindbar). */
function OrdnerZeigen({ pfad, text = false }: { pfad: string | undefined; text?: boolean }) {
  if (!pfad) return null;
  const wort = navigator.userAgent.includes("Windows") ? "Im Explorer zeigen" : "Im Finder zeigen";
  return (
    <button className={text ? "verweis" : "knopf knopf-klein"} title={pfad} onClick={() => openPath(pfad).catch(() => {})}>
      <FolderOpen size={text ? 12 : 14} strokeWidth={2} aria-hidden /> {wort}
    </button>
  );
}

/** Scans mit geprüfter lokaler Kopie, aber ohne Kopie auf dem NAS, in die Upload-Liste (schon dort: nichts). */
function fehlendeHochladen(s: ReturnType<typeof useScans>, liste: ScanAufKamera[]) {
  for (const x of liste) {
    const lokal = x.kopien.find((k) => !k.netz && k.zusammenfassung);
    if (!lokal || x.kopien.some((k) => k.netz) || s.posten.some((p) => p.scan === x.ordner)) continue;
    s.hochladen(lokal.pfad, x.ordner, angeboten(gemerkt<Stufe>("scanStufe", "import")), lokal.zusammenfassung?.mindestKopien ?? 2);
  }
}

/** Das NAS als Upload-Ziel: verbunden, gemerkt (verbindet sich selbst) oder noch nicht eingerichtet. */
function NasZeile() {
  const s = useScans();
  const [fehler, setFehler] = useState<string | null>(null);
  async function waehlen() {
    const pfad = await open({ directory: true, title: "Ablage auf dem NAS wählen (z. B. Footage/ingest)" });
    if (typeof pfad !== "string") return;
    setFehler(null);
    s.nasWaehlen(pfad).catch((err) => setFehler(String(err)));
  }
  return (
    <tr>
      <td className="zelle-pfad">
        NAS{s.nas ? ` · ${s.nas.name}` : ""}
        {s.nas && (
          <span className="unterzeile">
            <Pfad pfad={s.nas.pfad} />
          </span>
        )}
      </td>
      <td>
        {!s.nas ? (
          <>
            <Status ton="warn">Kein NAS eingerichtet: Scans warten auf der SSD</Status>
            <span className="unterzeile">
              Einmal im Finder mit der Freigabe des NAS verbinden (⌘K); der Ingest findet die Ablage selbst und verbindet sich danach von
              allein.
            </span>
            <span className="unterzeile">
              <button className="knopf knopf-klein" onClick={waehlen}>
                <FolderOpen size={14} strokeWidth={2} aria-hidden /> Ablage auf dem NAS wählen …
              </button>
            </span>
          </>
        ) : s.nasErreichbar ? (
          <Status ton="ok">Verbunden · Upload startet nach dem Einlesen von selbst</Status>
        ) : s.nasVerbindet ? (
          <Status ton="laeuft">Verbindet mit dem NAS …</Status>
        ) : (
          <>
            <Status ton="leise" title={s.nasFehler ?? undefined}>
              Nicht verbunden · der Ingest verbindet sich selbst, sobald ein Upload wartet
            </Status>
            <span className="unterzeile">
              {s.nasFehler && <span className="leise">{s.nasFehler} · </span>}
              <button className="knopf knopf-klein" onClick={() => s.nasVerbinden()} disabled={!s.nas.adresse}>
                <PlugZap size={14} strokeWidth={2} aria-hidden /> Jetzt verbinden
              </button>
              <button className="knopf knopf-klein" onClick={waehlen}>
                <FolderOpen size={14} strokeWidth={2} aria-hidden /> Andere Ablage …
              </button>
            </span>
          </>
        )}
        {fehler && (
          <span className="unterzeile">
            <Status ton="fehler">{fehler}</Status>
          </span>
        )}
      </td>
    </tr>
  );
}

/** Fortschritt eines Schritts (Hochladen oder Prüfen auf dem NAS) mit Balken, Tempo und Rest. */
function FortgangAnzeige({ f, titel, hinweis }: { f: Fortgang; titel: string; hinweis: string }) {
  const anteil = f.gesamt > 0 ? Math.min(1, f.bytes / f.gesamt) : 0;
  const sek = Math.max(1, (Date.now() - f.beginn) / 1000);
  const tempo = f.bytes / sek;
  return (
    <div className="gesamt" role="status">
      <strong>
        {titel} · <span className="zahl">{f.scan}</span>
      </strong>
      <div className="balken" role="progressbar" aria-valuenow={Math.round(anteil * 100)} aria-valuemin={0} aria-valuemax={100}>
        <div style={{ transform: `scaleX(${anteil.toFixed(4)})` }} />
      </div>
      <dl className="werte">
        <div>
          <dt>Fortschritt</dt>
          <dd className="zahl">{zahl(anteil * 100)} %</dd>
        </div>
        <div>
          <dt>{f.phase === "pruefen" ? "Zurückgelesen" : "Gelesen"}</dt>
          <dd className="zahl">
            {bytesText(f.bytes)} von {bytesText(f.gesamt)}
          </dd>
        </div>
        <div>
          <dt>Tempo</dt>
          <dd className="zahl">{bytesText(tempo)}/s</dd>
        </div>
        <div>
          <dt>Rest</dt>
          <dd className="zahl">{tempo > 0 ? dauerText((f.gesamt - f.bytes) / tempo) : "–"}</dd>
        </div>
      </dl>
      <span className="leise">{hinweis}</span>
    </div>
  );
}

/** Laufender Upload mit Fortschritt (Hochladen und Prüfen gleichzeitig), darunter die Warteschlange. */
export function UploadBlock() {
  const s = useScans();
  const [, setTakt] = useState(0);
  useEffect(() => {
    const t = setInterval(() => setTakt((n) => n + 1), 1000);
    return () => clearInterval(t);
  }, []);
  const offen = s.posten;
  const f = s.hochFortgang;
  const angehalten = s.posten.some((p) => p.zustand === "angehalten" || p.zustand === "unterbrochen");
  return (
    <section className="block" aria-labelledby="t-upload">
      <div className="block-kopf">
        <h2 id="t-upload">Upload aufs NAS</h2>
        {!s.nas ? (
          <Status ton="warn">Kein NAS eingerichtet</Status>
        ) : s.nasVerbindet ? (
          <Status ton="laeuft">Verbindet mit dem NAS …</Status>
        ) : (
          <Status ton={s.nasErreichbar ? "ok" : "leise"} title={s.nasFehler ?? undefined}>
            {s.nasErreichbar ? `NAS verbunden · ${s.nas.name}` : "NAS nicht verbunden · verbindet sich selbst"}
          </Status>
        )}
        {s.uploadAktiv ? (
          <button className="knopf knopf-klein" onClick={s.hochladenAnhalten}>
            <Pause size={14} strokeWidth={2} aria-hidden /> Anhalten
          </button>
        ) : (
          angehalten && (
            <button className="knopf knopf-klein" onClick={s.hochladenFortsetzen}>
              <Play size={14} strokeWidth={2} aria-hidden /> Fortsetzen
            </button>
          )
        )}
        {s.posten.some((p) => p.zustand === "fertig") && (
          <button className="knopf knopf-klein" onClick={s.erledigteEntfernen}>
            Erledigte ausblenden
          </button>
        )}
      </div>
      {f && (
        <FortgangAnzeige
          f={f}
          titel="Lädt hoch"
          hinweis="Bricht die Verbindung ab, setzt der Upload später an derselben Stelle fort. Schon Übertragenes wird nur gelesen, nicht nochmals gesendet."
        />
      )}
      {s.pruefFortgang && (
        <FortgangAnzeige
          f={s.pruefFortgang}
          titel="Prüft auf dem NAS (liest zurück, vergleicht mit der Kamera)"
          hinweis="Danach Bericht und Merkdatei für die Ada. Währenddessen lädt schon der nächste Scan hoch."
        />
      )}
      {offen.length === 0 && !f && !s.pruefFortgang ? (
        <p className="leer-zeile">Kein Upload offen.</p>
      ) : (
        <table className="tabelle">
          <tbody>
            {offen.map((p) => (
              <tr key={p.quelle}>
                <td>
                  <span className="zahl">{p.scan}</span>
                  <span className="unterzeile">
                    <Pfad pfad={p.quelle} />
                  </span>
                </td>
                <td>{STUFE_KURZ[p.stufe]}</td>
                <td>
                  <PostenStand p={p} />
                  {p.fehler && p.zustand !== "laeuft" && <span className="unterzeile leise">{p.fehler}</span>}
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      )}
    </section>
  );
}
