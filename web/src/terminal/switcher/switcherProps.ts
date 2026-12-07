/** Props of the terminal switcher. Types only: the two optional flags are part
 *  of the phone UI contract and are implemented later by the hub work, so the
 *  terminal and the hub can be built independently. Both default to false and
 *  `TermSwitcher` ignores them today. */
export type TermSwitcherProps = {
  currentId: string;
  /** Render the trigger as an icon button (no text). Default false. */
  iconOnly?: boolean;
  /** Present the switcher list as a bottom sheet instead of a popover.
   *  Default false. */
  sheet?: boolean;
};
