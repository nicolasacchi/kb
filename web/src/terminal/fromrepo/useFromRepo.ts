// What the form "From a repository" holds: the address, what the host made of it, and the clone of one press.

import { useEffect, useRef, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { loadNewProjectPlace, saveNewProjectPlace } from "../../api/prefs";
import { newKey } from "../owncopy/useOwnCopy";
import { folderIssue, placeIssue } from "../starts/newFolder";
import { shownFolder } from "../starts/startsModel";
import { beginClone, fetchMine, lookAt, type CloneAsk, type LookAsk, type TermClone, type TermCloneLook, type TermRepo } from "./clonesApi";
import { isLargeRepo, lookIssue, offeredRepos, repoRefusal, withoutPassword } from "./cloneWords";

const TYPING_MS = 350;

const same = (a: LookAsk, b: LookAsk): boolean => a.address === b.address && a.parent === b.parent && a.name === b.name;

export interface FromRepo {
  address: string;
  setAddress: (address: string) => void;
  /** A password stood in it and was taken out. */
  hadPassword: boolean;
  /** The person's own that what was typed may mean. */
  offered: readonly TermRepo[];
  /** What the address is; undefined while the host reads it. */
  look: TermCloneLook | undefined;
  /** Why this cannot be fetched, or null. */
  issue: string | null;
  name: string;
  setName: (name: string) => void;
  shownPlace: string;
  setPlace: (place: string) => void;
  latest: boolean;
  setLatest: (latest: boolean) => void;
  /** It is known to be large. */
  large: boolean;
  modules: boolean;
  setModules: (modules: boolean) => void;
  changing: boolean;
  setChanging: (changing: boolean) => void;
  begin: (launch: CloneAsk["launch"], message: string | undefined, signal: AbortSignal) => Promise<TermClone>;
  reset: () => void;
}

/** `on`: the form is there. `usual`: where projects go when nobody chose. */
export function useFromRepo(on: boolean, usual: string): FromRepo {
  const [address, setAddress] = useState("");
  const [hadPassword, setHadPassword] = useState(false);
  const [nameAs, setNameAs] = useState<string | null>(null);
  const [chosen, setChosen] = useState(loadNewProjectPlace);
  const [placeAs, setPlaceAs] = useState<string | null>(null);
  const [latest, setLatest] = useState(false);
  const [modules, setModules] = useState(false);
  const [changing, setChanging] = useState(false);
  const [ask, setAsk] = useState<LookAsk>({ address: "", parent: "" });
  const held = useRef<{ what: string; key: string; clone: CloneAsk } | null>(null);

  const place = placeAs?.trim() ?? chosen ?? usual;
  const typedName = nameAs?.trim();
  const text = address.trim();
  const partIssue = (typedName === undefined ? null : folderIssue(typedName)) ?? placeIssue(place, typedName ?? "");
  const askable = on && text !== "" && partIssue === null;

  useEffect(() => {
    if (!askable) return;
    const now: LookAsk = { address: text, parent: place, ...(typedName === undefined ? {} : { name: typedName }) };
    const t = setTimeout(() => setAsk((was) => (same(was, now) ? was : now)), TYPING_MS);
    return () => clearTimeout(t);
  }, [askable, text, place, typedName]);

  const looked = useQuery({
    queryKey: ["term", "clone-look", ask.address, ask.parent, ask.name ?? ""] as const,
    queryFn: ({ signal }) => lookAt(ask, signal),
    enabled: askable && ask.address !== "",
    staleTime: 0,
    gcTime: 0,
    retry: false,
    refetchOnWindowFocus: false,
  });
  const mine = useQuery({
    queryKey: ["term", "clone-mine"] as const,
    queryFn: ({ signal }) => fetchMine(signal),
    enabled: on,
    staleTime: 5 * 60_000,
    retry: false,
    refetchOnWindowFocus: false,
  });
  const repos = mine.data?.repos ?? [];

  const isNow = ask.address === text && ask.parent === place && ask.name === typedName;
  const look = askable && isNow ? looked.data : undefined;
  let issue: string | null;
  if (text === "") issue = "Type the address of a repository first.";
  else if (partIssue !== null) issue = partIssue;
  else if (look !== undefined) issue = lookIssue(look);
  else if (isNow && looked.isError) issue = repoRefusal(looked.error);
  else issue = "One moment: kb reads the address.";

  return {
    address,
    setAddress: (next) => {
      const { text: clean, had } = withoutPassword(next);
      setHadPassword(had || (hadPassword && clean !== ""));
      setAddress(clean);
      setNameAs(null);
    },
    hadPassword,
    offered: offeredRepos(repos, address),
    look,
    issue,
    name: nameAs ?? look?.name ?? "",
    setName: setNameAs,
    shownPlace: placeAs ?? shownFolder(place),
    setPlace: setPlaceAs,
    latest,
    setLatest,
    large: isLargeRepo(repos, address),
    modules,
    setModules,
    changing,
    setChanging,
    begin: async (launch, message, signal) => {
      const clone: CloneAsk = { address: text, parent: place, name: look?.name ?? "", latest, modules, launch, ...(message === undefined ? {} : { message }) };
      // A name that nobody typed is no part of what was asked: once the clone runs, the host offers the next one.
      const what = JSON.stringify({ ...clone, name: typedName });
      if (held.current?.what !== what) held.current = { what, key: newKey(), clone };
      const { key, clone: asked } = held.current;
      // Without an answer, or with one that was refused on the way (the sign-in ran out), it may run: the key stays, and
      // the next press is the same clone. The host keeps no key of a clone that did not begin.
      const row = await beginClone(key, asked, signal);
      held.current = null;
      if (placeAs !== null) saveNewProjectPlace(place);
      return row;
    },
    reset: () => {
      setAddress("");
      setHadPassword(false);
      setNameAs(null);
      setChosen(loadNewProjectPlace());
      setPlaceAs(null);
      setLatest(false);
      setModules(false);
      setChanging(false);
      held.current = null;
    },
  };
}
