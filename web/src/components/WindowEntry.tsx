// WINDOWS: `/w/p/<project>` and `/w/g/<group id>` open a window of kb that is about one project or one named group. An
// app window can be told apart by the path of the address it was opened with, and only by that, so each choice has a
// path. It is a way in and no more: the page goes on at once at the ordinary address of the Terminals page (replace, so
// Back does not stop here), with the words for the launcher when it had any. One grammar of addresses stays the truth.

import type { ReactElement } from "react";
import { Navigate, useLocation, useParams } from "react-router-dom";
import { scopeFrom } from "../terminal/hub/scopeHere";
import { HUB_PATH, buildHubUrl, parseHubUrl } from "../terminal/hub/termHub";

export default function WindowEntry(): ReactElement {
  const { project, group } = useParams();
  const { search, state } = useLocation();
  const { filter, launch, resume, anyway, past, from } = parseHubUrl(HUB_PATH, search);
  return <Navigate replace to={buildHubUrl({ scope: scopeFrom(project, group), filter, launch, resume, anyway, past, from })} state={state as unknown} />;
}
