/** Props of the terminal switcher. `iconOnly` and `sheet` are the phone UI contract;
 *  they default to false and then the markup and CSS are exactly the desktop
 *  switcher's. `TermSwitcher` implements both (PHUIHUB). */
export type TermSwitcherProps = {
  /** The terminal of the page; null on the Terminals page, which shows none. */
  currentId: string | null;
  /** Render the trigger as an icon button (no text). Default false. */
  iconOnly?: boolean;
  /** Present the switcher list as a bottom sheet instead of a popover.
   *  Default false. */
  sheet?: boolean;
  /** Counts the "Open beside" presses of the title bar's More menu: each new one opens the list to
   *  ask which terminal opens beside this one. Popover only. */
  askBeside?: number;
  /** No button: the list opens by its key alone (KEYJUMP). For the places that have no title bar: the card of a
   *  terminal that ended, and the Terminals page. */
  keyOnly?: boolean;
};
