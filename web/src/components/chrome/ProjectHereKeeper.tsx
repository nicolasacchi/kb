import { useEffect } from "react";
import { useQuery } from "@tanstack/react-query";
import { useLocation } from "react-router-dom";
import { fetchProjectCorpora } from "../../api/projectCorpora";
import { useKbs } from "../../hooks/useKbs";
import { useSessionCard } from "../../hooks/useSessionCard";
import { documentCorpora } from "../../lib/corpora";
import { getProjectHere, placeKey, placeOf, setProjectHere } from "../../lib/projectHere";
import { cwdBasename } from "../../terminal/binding";
import { useTerms } from "../../terminal/useTerms";

/// Mounted once at the app root: keeps `lib/projectHere.ts` right, so that the corpus menu and the "save in" lists have
/// their answer before they open and nothing is put in later. It reads what the page reads anyway (the terminal's row,
/// the conversation's card) and asks one short question of its own. Renders nothing.
export default function ProjectHereKeeper() {
  const { pathname } = useLocation();
  const place = placeOf(pathname);
  if (place?.kind === "terminal") return <OfTerminal id={place.id} />;
  if (place?.kind === "session") return <OfSession id={place.id} />;
  return place ? <Ask place={placeKey(place)} project={place.id} /> : <Ask place={null} project="" />;
}

function OfTerminal({ id }: { id: string }) {
  const { terms } = useTerms();
  const row = terms.find((t) => t.id === id);
  return <Ask place={placeKey({ kind: "terminal", id })} project={row?.project ?? cwdBasename(row?.cwd) ?? ""} />;
}

function OfSession({ id }: { id: string }) {
  const { card } = useSessionCard(id);
  return <Ask place={placeKey({ kind: "session", id })} project={card?.summary.project_slug ?? ""} />;
}

/// `place` null: a page of no project. The last one still counts there.
function Ask({ place, project }: { place: string | null; project: string }): null {
  const asked = place === null ? getProjectHere().project : project;
  const { data: kbs } = useKbs();
  // Projects come and go with the sessions, and no event says so: an answer counts for five minutes (#23).
  const { data } = useQuery({
    queryKey: ["project-corpora", asked],
    queryFn: ({ signal }) => fetchProjectCorpora(asked, signal),
    staleTime: 5 * 60_000,
    retry: false,
  });
  useEffect(() => {
    const before = getProjectHere();
    const documents = new Set(documentCorpora(kbs ?? []).map((k) => k.name));
    setProjectHere({
      place: place ?? before.place,
      onPage: place !== null,
      project: asked,
      label: data?.label ?? "",
      corpora: (data?.corpora ?? []).map((c) => c.kb).filter((kb) => documents.has(kb)),
      // The same for every project: the last answer holds until the next one is here.
      outside: data?.outside ?? before.outside,
    });
  }, [place, asked, kbs, data]);
  return null;
}
