/** Props of the terminal switcher. Both optional flags are the phone UI contract;
 *  they default to false and then the markup and CSS are exactly the desktop
 *  switcher's. `TermSwitcher` implements both (PHUIHUB). */
export type TermSwitcherProps = {
  currentId: string;
  /** Render the trigger as an icon button (no text). Default false. */
  iconOnly?: boolean;
  /** Present the switcher list as a bottom sheet instead of a popover.
   *  Default false. */
  sheet?: boolean;
  /** Counts the "Open beside" presses of the title bar's More menu: each new one opens the list to
   *  ask which terminal opens beside this one. Popover only. */
  askBeside?: number;
};
