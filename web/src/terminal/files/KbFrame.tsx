// A document of kb in the file layer: the page itself, on its own address, in the frame the reader uses. Its comments,
// its versions and the rest are the reader's: "Open in kb" goes there.

import type { ReactElement } from "react";
import { useArtifactHostSuffix } from "../../hooks/useArtifactHost";
import { artifactOrigin } from "../../lib/artifactHost";
import { ARTIFACT_SANDBOX } from "../../lib/artifactSandbox";

export function KbFrame({ kb, id, title }: { kb: string; id: string; title: string }): ReactElement {
  const suffix = useArtifactHostSuffix();
  return <iframe key={`${kb}/${id}`} className="kb-seelayer__page" title={title} src={`${artifactOrigin(id, kb, suffix)}/`} sandbox={ARTIFACT_SANDBOX} data-testid="see-kb" />;
}
