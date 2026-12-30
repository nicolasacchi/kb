// "..." of a row in the Worklog: what else can be done with that session, beside opening it and going on with it.

import { useState, type ReactElement } from "react";
import { Icon } from "@kb/ui/icons";
import { Menu } from "@kb/ui/Menu";
import { RENAME_LABEL, RenameSession } from "../RenameSession";

export function RowMenu({ sid, title, tabIndex }: { sid: string; title: string; tabIndex: number }): ReactElement {
  const [renaming, setRenaming] = useState(false);
  return (
    <>
      <Menu
        align="end"
        trigger={{ label: `More for ${title}`, icon: <Icon.More aria-hidden="true" />, className: "kb-ibtn", testId: "worklog-row-menu", tabIndex }}
        items={[
          {
            id: "rename",
            label: RENAME_LABEL,
            icon: <Icon.Pen aria-hidden="true" />,
            attrs: { "data-testid": "worklog-rename" },
            onSelect: () => setRenaming(true),
          },
        ]}
      />
      {renaming ? <RenameSession sid={sid} title={title} onClose={() => setRenaming(false)} /> : null}
    </>
  );
}
