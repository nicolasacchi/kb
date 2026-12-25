// HUBHOST — the session page's Resume section door into the Terminals hub's
// launcher. Launching is the hub's job now (confirm step included): this only
// links to `/terminals?launch=1&resume=<sid>` and never POSTs.

import { ContinueInTerminal, useContinueDoor } from "./ContinueInTerminal";

export function ResumeInTerminal({
  sessionId,
  hasLiveTerminal,
}: {
  sessionId: string;
  /// `card.terminal.available`: a live bound terminal already exists, and the page shows it.
  hasLiveTerminal: boolean;
}) {
  const session = { session_id: sessionId };
  const door = useContinueDoor(session);
  if (door === null || hasLiveTerminal) return null;
  return (
    <div className="kb-ses__handoff" data-testid="session-resume-term">
      <div className="kb-ses__handoff-actions">
        <ContinueInTerminal session={session} className="kb-ses__resume-copy" />
      </div>
    </div>
  );
}
