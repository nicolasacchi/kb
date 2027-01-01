// WINDOWS: "Put on the phone" in the menu of a group and in the menu of a page that is about one project or group, and
// the line in its window that says how (`windowApp.ts`). Only on a phone, and not where the page runs as an app already.

import type { ReactElement } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { Icon } from "@kb/ui/icons";
import type { MenuEntry } from "@kb/ui/Menu";
import { toast } from "../../lib/toast";
import { changeGroup, groupRefusal } from "../groups/groupMoves";
import { useGroups } from "../groups/useGroups";
import { appScope, useScope, type Scope } from "./scopeHere";
import { install, putOnPhone, runsAsApp, useOffer, windowAppHref } from "./windowApp";

export function phoneEntries(scope: Scope, phone: boolean, go = (): void => putOnPhone(scope)): MenuEntry[] {
  if (!phone || windowAppHref(scope) === null || runsAsApp()) return [];
  return [{ id: "on-phone", label: "Put on the phone", icon: <Icon.TerminalHub aria-hidden="true" />, onSelect: go, attrs: { "data-testid": "put-on-phone" } }];
}

/**
 * The same, and a group that an agent made is kept first: kb tidies one away when its last terminal ends, and a new one
 * of that name has another id, so the icon would lead to nothing for good.
 */
export function usePhoneEntries(scope: Scope | null, phone: boolean): MenuEntry[] {
  const qc = useQueryClient();
  const { open } = useGroups(false);
  if (scope === null) return [];
  const group = "group" in scope ? open.find((g) => g.id === scope.group) : undefined;
  if (group?.made_by === undefined || group.kept) return phoneEntries(scope, phone);
  return phoneEntries(scope, phone, () => {
    changeGroup(qc, group.id, { keep: true }).then(
      () => putOnPhone(scope),
      (e: unknown) => toast.err(`${group.name} is not put on the phone: ${groupRefusal(e)}`),
    );
  });
}

/** In the menu of the Terminals page. A project has no menu of its own on a phone: its chip is pressed first. */
export function PhoneItem({ leave }: { leave: (then: () => void) => void }): ReactElement | null {
  const scope = useScope();
  const [entry] = usePhoneEntries(scope, true);
  if (scope === null || entry === undefined) return null;
  return (
    <button type="button" className="kb-hubsheet__item" data-testid="put-on-phone" onClick={() => leave(entry.onSelect)}>
      <Icon.TerminalHub aria-hidden="true" />
      <span>
        Put {"project" in scope ? <bdi>{scope.project}</bdi> : "this group"} on the phone
      </span>
    </button>
  );
}

/** In the window of a group or project that is not installed. `name`: null while it is not known, or the group is gone. */
export function PhoneAppNote({ name }: { name: string | null }): ReactElement | null {
  const offer = useOffer();
  if (name === null || appScope() === null || runsAsApp()) return null;
  return (
    <div className="kb-hub__app" data-testid="phone-app-note" data-offer={offer} role="status">
      {offer === "installed" ? (
        <p>
          <bdi>{name}</bdi> is on the phone. Open it from its icon.
        </p>
      ) : offer === "offered" ? (
        <>
          <p>
            An icon for <bdi>{name}</bdi>
          </p>
          <button type="button" className="kb-hub__app-btn" data-testid="phone-app-install" onClick={() => install()}>
            Install
          </button>
        </>
      ) : (
        <p>
          For an icon of <bdi>{name}</bdi>: the menu of Chrome, Add to Home screen, Install. If Chrome says it is installed already, remove
          the icon of kb first and add it again after this one.
        </p>
      )}
    </div>
  );
}
