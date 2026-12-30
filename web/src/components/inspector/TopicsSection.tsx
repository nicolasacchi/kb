import { useState } from "react";
import { PanelFold } from "@kb/ui/SidePanel";

// Contents: the document's own headings, for the phone's sheet (a wide window
// has them beside the page, TocSpy). Open, unless it was closed by hand: that is
// kept in localStorage. The list comes from the document's frame
// (PreviewInspector asks for the exact origin); this only draws it.

export type TopicHeading = { id: string; text: string; level: number };

export const TOPICS_OPEN_KEY = "kb:inspector-topics-open";

function readOpen(): boolean {
  try {
    return localStorage.getItem(TOPICS_OPEN_KEY) !== "0";
  } catch {
    return true;
  }
}

export default function TopicsSection({
  items,
  activeId,
  onJump,
}: {
  items: readonly TopicHeading[];
  activeId: string | null;
  onJump: (id: string) => void;
}) {
  const [open, setOpen] = useState(readOpen);
  // One heading is the document's own title, and none may only mean that the
  // frame has not sent them yet: nothing to list, so no header.
  if (items.length < 2) return null;
  return (
    <PanelFold
      title={`Contents (${items.length})`}
      testId="rail-contents"
      open={open}
      onOpen={(next) => {
        setOpen(next);
        try {
          localStorage.setItem(TOPICS_OPEN_KEY, next ? "1" : "0");
        } catch {
          // localStorage denied — state still updates this session.
        }
      }}
    >
      <div className="kb-pinsp__toc">
        {items.map((h) => (
          <button
            key={h.id}
            type="button"
            className={`kb-pinsp__toc-row kb-pinsp__toc-row--l${h.level}${h.id === activeId ? " is-on" : ""}`}
            aria-current={h.id === activeId ? "location" : undefined}
            onClick={() => onJump(h.id)}
          >
            {h.text}
          </button>
        ))}
      </div>
    </PanelFold>
  );
}
