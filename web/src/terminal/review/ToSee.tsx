// "To see" on a card of the To review page: what the finished turn left to look at, one small row between the answer
// and the reply. Nothing at all when there is nothing, or when it could not be found out. Which entries, and why
// each belongs to this turn: `toSeeModel.ts`.
//
// The reply field stays where it is: when the turn itself says that there will be entries, the row's room is there
// with the answer. What only the lists know comes late, and not while the keyboard is in the card.
//
// One read for each end of a turn (`["term","to-see",…]`: finite staleTime, no poll, no event), when the card may
// load its text. Every tile has its size before its picture is there.

import { memo, useEffect, useLayoutEffect, useMemo, useRef, useState, type CSSProperties, type ReactElement } from "react";
import { useQuery } from "@tanstack/react-query";
import { Link, useLocation } from "react-router-dom";
import { Icon } from "@kb/ui/icons";
import type { Turn } from "../../api/generated/Turn";
import { useKbs } from "../../hooks/useKbs";
import { toast } from "../../lib/toast";
import { displayName } from "../files/displayName";
import { downloadFile } from "../files/filesApi";
import type { OpenPicture } from "../gfx/attach";
import type { MediaCacheOptions, MediaResult } from "../gfx/media";
import { keepsPictures } from "../harnessCaps";
import { Lightbox } from "../Lightbox";
import { DriveError } from "../phone/driveApi";
import { makePictures, PICTURE_MAX, pictureHref, readToSee, type SeePictures } from "./seeApi";
import { SeeFileLayer } from "./SeeFileLayer";
import { SEE_SHOWN, toSee, type SeeEntry, type SeeLooked, type SeePaper, type SeePicture, type SeeShown } from "./toSeeModel";
import "./toSee.css";

/** The turn is over: its files change no more. Later than this a page that is opened again looks again. */
const SEE_STALE_MS = 5 * 60_000;
/** So many pictures are loaded for a card, at most; the others show their name. */
export const PREVIEWS = 12;
/** So many characters at the end of a name are never cut. */
const NAME_END = 12;
const BACK_KEY = "kb.review.back";

type Picture = SeePicture | SeeShown | SeeLooked;
const isPicture = (e: SeeEntry): e is Picture => e.kind === "picture" || e.kind === "shown" || e.kind === "looked";
/** All of its name: the path where one is known. */
const wholeName = (e: Picture): string => displayName(e.kind === "shown" ? e.name : (e.path ?? e.name));
const NONE: readonly SeeEntry[] = [];

/** Something in this card has the keyboard: the operator writes, or is about to press. */
const hasKeyboard = (termId: string): boolean => (document.activeElement?.closest(`[data-review-card="${termId}"]`) ?? null) !== null;

/**
 * Brings the page back to this card when the operator comes back from a document he opened here. The mark names the
 * page's own entry in the browser's history, so no other visit is moved. Returns what sets it.
 */
function useBackToCard(termId: string): () => void {
  const { key } = useLocation();
  const mark = `${key} ${termId}`;
  useEffect(() => {
    try {
      if (sessionStorage.getItem(BACK_KEY) !== mark) return;
      sessionStorage.removeItem(BACK_KEY);
    } catch {
      return;
    }
    document.querySelector(`[data-review-card="${termId}"]`)?.scrollIntoView?.({ block: "start" });
  }, [mark, termId]);
  return () => {
    try {
      sessionStorage.setItem(BACK_KEY, mark);
    } catch {
      // A browser that keeps nothing: Back leads to the top of the page.
    }
  };
}

/** The name in two parts: the first gives way when there is no room, the end stays. */
function Name({ name }: { name: string }): ReactElement {
  const chars = Array.from(displayName(name));
  const at = Math.max(0, chars.length - NAME_END);
  return (
    <span className="kb-tosee__name" dir="auto">
      <span className="kb-tosee__start">{chars.slice(0, at).join("")}</span>
      <span className="kb-tosee__end">{chars.slice(at).join("")}</span>
    </span>
  );
}

function Face({ icon, word }: { icon: ReactElement; word: string }): ReactElement {
  return (
    <span className="kb-tosee__face">
      {icon}
      <span>{word}</span>
    </span>
  );
}

function PictureTile({ entry, href, preview, pictures, onOpen }: { entry: Picture; href: string; preview: boolean; pictures: SeePictures | null; onOpen: () => void }): ReactElement {
  const [got, setGot] = useState<MediaResult | undefined>(undefined);
  useEffect(() => {
    if (!preview || pictures === null) return;
    let on = true;
    void pictures.media.load(href).then((r) => {
      if (on) setGot(r);
    });
    return () => {
      on = false;
    };
  }, [preview, pictures, href]);
  const full = wholeName(entry);
  const large = entry.kind === "picture" && entry.bytes !== null && entry.bytes > PICTURE_MAX;
  const looked = entry.kind === "looked";
  const what = entry.kind !== "shown" && entry.path !== null ? `picture ${full}` : full;
  return (
    <button type="button" className="kb-tosee__item" data-testid="see-picture" title={full} aria-label={`Open ${what}${looked ? ", looked at" : ""}`} onClick={onOpen}>
      {got !== undefined && got !== "missing" ? (
        <span className="kb-tosee__face">
          <img className="kb-tosee__img" src={got.url} alt="" decoding="async" draggable={false} onError={() => setGot("missing")} />
        </span>
      ) : (
        <Face icon={<Icon.ImageFrame aria-hidden="true" />} word={large ? "Large picture" : got === "missing" ? "No preview" : "Picture"} />
      )}
      {looked ? <span className="kb-tosee__how">looked at</span> : null}
      <Name name={entry.name} />
    </button>
  );
}

function FileTile({ entry, saving, onOpen }: { entry: SeePaper; saving: boolean; onOpen: () => void }): ReactElement {
  const full = displayName(entry.path);
  const pdf = entry.ext === "pdf";
  const word = entry.kind === "page" ? "Page" : pdf ? "PDF, download" : entry.ext === "svg" ? "SVG drawing" : "Markdown";
  const label = pdf ? `Download ${full}` : `Open ${entry.kind === "page" ? "page" : "document"} ${full}`;
  return (
    <button type="button" className="kb-tosee__item kb-tosee__item--wide" data-testid="see-file" title={full} aria-label={label} aria-busy={saving || undefined} onClick={onOpen}>
      <Face icon={pdf ? <Icon.Download aria-hidden="true" /> : entry.kind === "page" ? <Icon.File aria-hidden="true" /> : <Icon.Doc aria-hidden="true" />} word={word} />
      <Name name={entry.name} />
    </button>
  );
}

interface RowProps {
  termId: string;
  /** The terminal's name. */
  name: string;
  phone: boolean;
  look: CSSProperties;
  /** Test seam: fetch, URL and decode of the pictures. */
  mediaOptions?: MediaCacheOptions;
}

function Row({ entries, onLeave, termId, name, phone, look, mediaOptions }: RowProps & { entries: readonly SeeEntry[]; onLeave: () => void }): ReactElement {
  const list = useRef<HTMLUListElement>(null);
  const [all, setAll] = useState(false);
  const [file, setFile] = useState<SeePaper | null>(null);
  const [picture, setPicture] = useState<OpenPicture | null>(null);
  const [saving, setSaving] = useState<string | null>(null);
  const [pictures, setPictures] = useState<SeePictures | null>(null);
  const options = useRef(mediaOptions);
  const hasPictures = entries.some(isPicture);
  useEffect(() => {
    if (!hasPictures) return;
    const p = makePictures(options.current);
    setPictures(p);
    return () => {
      p.media.dispose();
      setPictures(null);
    };
  }, [hasPictures]);

  // The button that was pressed is gone: the keyboard goes to the first of what it brought.
  useLayoutEffect(() => {
    if (all) list.current?.children[SEE_SHOWN]?.querySelector<HTMLElement>("a, button")?.focus();
  }, [all]);

  const save = async (f: SeePaper): Promise<void> => {
    if (saving !== null) return;
    setSaving(f.key);
    try {
      await downloadFile(termId, "cwd", f.path, f.path.slice(f.path.lastIndexOf("/") + 1), { bytes: f.bytes ?? undefined });
    } catch (e) {
      toast.err(`${displayName(f.name)}: ${e instanceof DriveError ? displayName(e.detail) : "Could not download the file."}`);
    } finally {
      setSaving(null);
    }
  };

  const shown = all ? entries : entries.slice(0, SEE_SHOWN);
  const rest = entries.length - shown.length;
  let previews = 0;
  return (
    <div className="kb-tosee" role="group" aria-label={`To see from ${name}`} data-testid="review-tosee" data-phone={phone ? "" : undefined}>
      <p className="kb-tosee__title">To see</p>
      <ul className="kb-tosee__row" ref={list}>
        {shown.map((e) => {
          let tile: ReactElement;
          if (e.kind === "kb") {
            tile = (
              <Link className="kb-tosee__item kb-tosee__item--wide" data-testid="see-doc" to={e.href} title={displayName(e.name)} aria-label={`Open ${displayName(e.name)} in kb`} onClick={onLeave}>
                <Face icon={<Icon.BookOpen aria-hidden="true" />} word="In kb" />
                <Name name={e.name} />
              </Link>
            );
          } else if (isPicture(e)) {
            const href = pictureHref(termId, e);
            const preview = previews < PREVIEWS && !(e.kind === "picture" && e.bytes !== null && e.bytes > PICTURE_MAX);
            if (preview) previews += 1;
            const open = (): void => {
              pictures?.open(href);
              setPicture({ id: 0, sha: href, mime: "", w: 0, h: 0, name: wholeName(e) });
            };
            tile = <PictureTile entry={e} href={href} preview={preview} pictures={pictures} onOpen={open} />;
          } else {
            tile = <FileTile entry={e} saving={saving === e.key} onOpen={() => (e.ext === "pdf" ? void save(e) : setFile(e))} />;
          }
          return <li key={e.key}>{tile}</li>;
        })}
        {rest > 0 ? (
          <li className="kb-tosee__more">
            <button type="button" className="kb-review__btn" data-testid="see-more" aria-label={`and ${rest} more to see from ${name}`} onClick={() => setAll(true)}>
              {`and ${rest} more`}
            </button>
          </li>
        ) : null}
      </ul>
      {file !== null ? <SeeFileLayer termId={termId} file={file} look={look} phone={phone} saving={saving === file.key} onSave={(f) => void save(f)} onClose={() => setFile(null)} /> : null}
      {pictures !== null ? <Lightbox picture={picture} media={pictures.media} onClose={() => setPicture(null)} /> : null}
    </div>
  );
}

/** The room of the row before its entries are all known: its size without its contents. */
function Place({ entries, phone }: { entries: readonly SeeEntry[]; phone: boolean }): ReactElement {
  const rest = entries.length - SEE_SHOWN;
  return (
    <div className="kb-tosee kb-tosee--place" aria-hidden="true" data-testid="review-tosee-place" data-phone={phone ? "" : undefined}>
      <p className="kb-tosee__title">To see</p>
      <ul className="kb-tosee__row">
        {entries.slice(0, SEE_SHOWN).map((e) => (
          <li key={e.key}>
            <span className={isPicture(e) ? "kb-tosee__item" : "kb-tosee__item kb-tosee__item--wide"} />
          </li>
        ))}
        {rest > 0 ? (
          <li className="kb-tosee__more">
            <span className="kb-review__btn">{`and ${rest} more`}</span>
          </li>
        ) : null}
      </ul>
    </div>
  );
}

export interface ToSeeProps extends RowProps {
  sid: string;
  harness: string;
  cwd: string;
  /** Unix seconds the turn ended. */
  finished: number;
  /** Nothing is read before this is true. */
  load: boolean;
  /** The agent's turns since the operator's last prompt; null while they are not known. */
  turns: readonly Turn[] | null;
}

export const ToSee = memo(function ToSee({ sid, harness, cwd, finished, load, turns, ...row }: ToSeeProps): ReactElement | null {
  const { termId } = row;
  const onLeave = useBackToCard(termId);
  const { data } = useQuery({
    queryKey: ["term", "to-see", termId, sid, finished] as const,
    queryFn: ({ signal }) => readToSee(termId, sid, signal),
    enabled: load,
    staleTime: SEE_STALE_MS,
    retry: false,
    // Without a network it fails at once instead of waiting for one: what the turn itself says is shown then.
    networkMode: "always",
    refetchOnWindowFocus: false,
    refetchOnReconnect: false,
  });
  // What a session told kb to remember is in a corpus of memories: nothing to look at.
  const asks = data !== undefined && data.docs.length > 0;
  const kbs = useKbs({ enabled: asks });
  const waits = asks && kbs.isPending;
  const stored = keepsPictures(harness);
  /** What the turn alone tells. A file that is gone again is still among it. */
  const told = useMemo(() => (turns === null ? NONE : toSee({ cwd, finished, turns, stored, recent: null, docs: [] })), [turns, stored, cwd, finished]);
  /** Null while the lists are not there. */
  const found = useMemo(() => {
    if (turns === null || data === undefined || waits) return null;
    const memories = new Set((kbs.data ?? []).filter((k) => k.memory_scope != null).map((k) => k.name));
    return toSee({ cwd, finished, turns, stored, recent: data.recent, docs: data.docs.filter((d) => !memories.has(d.kb)) });
  }, [turns, data, waits, kbs.data, stored, cwd, finished]);

  // "free": the answer is there and nothing to see so far. "shut": something came too late; the next visit shows it.
  const room = useRef<"waits" | "free" | "taken" | "shut">("waits");
  if (turns !== null && (room.current === "waits" || room.current === "free")) {
    if ((found ?? told).length === 0) room.current = "free";
    else room.current = room.current === "waits" || !hasKeyboard(termId) ? "taken" : "shut";
  }
  if (room.current !== "taken") return null;
  if (found !== null && found.length > 0) return <Row {...row} entries={found} onLeave={onLeave} />;
  if (found !== null && !hasKeyboard(termId)) {
    room.current = "free";
    return null;
  }
  return <Place entries={told} phone={row.phone} />;
});
