import { memo, useState } from "react";
import { Link } from "react-router-dom";
import { Icon } from "@kb/ui/icons";
import { IconBtn } from "@kb/ui/IconBtn";
import { Menu } from "@kb/ui/Menu";
import { MoreSheet } from "@kb/ui/MoreSheet";
import { excludeArtifact } from "../../api/client";
import { artifactHref } from "../../lib/artifactHref";
import { artifactDownloadUrl, triggerDownload } from "../../lib/download";
import { docWord, plainDay, type ReadFacts } from "../../lib/library";
import { toast } from "../../lib/toast";
import { useConfirm } from "../ConfirmProvider";

/** What a row needs to know: a listed document and a search hit both have it. */
export type RowDoc = ReadFacts & { id: string; title: string; source_relative: string };

// One document: its title, then one quiet line with a word on where you are with it and a day. The whole row is one
// link; what can be done to the document is behind its "...".
function DocRow({
  doc,
  kb,
  corpus,
  since,
  nowMs,
  when,
  height,
  phone,
  tabStop = true,
}: {
  doc: RowDoc;
  kb: string;
  /** Named only where the list holds more than one corpus. */
  corpus?: string;
  since: number | null;
  nowMs: number;
  /** The day the line gives; the document's own last change without it. */
  when?: string;
  height: number;
  phone: boolean;
  /** false: this row's controls are reached with the arrow keys, not with Tab. */
  tabStop?: boolean;
}) {
  const title = doc.title || doc.source_relative;
  const word = docWord(doc, since);
  const day = when ?? plainDay(doc.mtime_unix, nowMs);
  return (
    <div className="kb-lib__row" style={{ height }}>
      <Link
        to={artifactHref(kb, doc.source_relative)}
        className="kb-lib__open"
        tabIndex={tabStop ? undefined : -1}
        aria-label={`Open ${title}`}
      />
      <span className="kb-lib__name">{title}</span>
      <span className="kb-lib__facts">
        {word && (
          <span className="kb-lib__word" data-word={word.kind}>
            {word.word}
          </span>
        )}
        {day && <span>{day}</span>}
        {corpus && <span className="kb-lib__corpus">{corpus}</span>}
      </span>
      <RowActions kb={kb} id={doc.id} sourceRelative={doc.source_relative} title={title} phone={phone} tabStop={tabStop} />
    </div>
  );
}

function RowActions({
  kb,
  id,
  sourceRelative,
  title,
  phone,
  tabStop,
}: {
  kb: string;
  id: string;
  sourceRelative: string;
  title: string;
  phone: boolean;
  tabStop: boolean;
}) {
  const confirm = useConfirm();
  const [open, setOpen] = useState(false);
  const download = () => triggerDownload(artifactDownloadUrl(kb, id));
  const hide = async () => {
    const ok = await confirm({
      title: "Hide from kb?",
      body: `“${title}” leaves the Library and Search. The file stays where it is, with its comments and where you were in it. You can bring it back in Settings, under Excluded.`,
      confirmLabel: "Hide",
    });
    if (!ok) return;
    try {
      await excludeArtifact(kb, sourceRelative);
      toast.ok("Hidden from kb");
    } catch (e) {
      toast.err(`It was not hidden: ${e instanceof Error ? e.message : String(e)}`);
    }
  };
  const label = `More for ${title}`;
  const tab = tabStop ? undefined : -1;
  if (phone) {
    return (
      <span className="kb-lib__acts">
        <IconBtn
          className="kb-lib__more"
          label={label}
          icon={<Icon.More aria-hidden />}
          tabIndex={tab}
          aria-haspopup="dialog"
          aria-expanded={open}
          onClick={() => setOpen(true)}
        />
        {open && (
          <MoreSheet
            open
            onClose={() => setOpen(false)}
            title={title}
            rows={[
              { label: "Download", icon: <Icon.Download />, onSelect: download },
              { label: "Hide from kb", icon: <Icon.EyeOff />, onSelect: () => void hide() },
            ]}
          />
        )}
      </span>
    );
  }
  return (
    // Not `fixed`: under the last row the page grows by the menu, a fixed one would end below the window.
    <span className="kb-lib__acts">
      <Menu
        align="end"
        trigger={{ label, className: "kb-lib__more", icon: <Icon.More aria-hidden />, tabIndex: tab }}
        items={[
          { id: "download", label: "Download", icon: <Icon.Download />, onSelect: download },
          { id: "hide", label: "Hide from kb", icon: <Icon.EyeOff />, onSelect: () => void hide() },
        ]}
      />
    </span>
  );
}

export default memo(DocRow);
