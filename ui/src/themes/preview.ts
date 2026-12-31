// THEMES - the picker's half of `apply.ts`, apart from what every page loads.
import { applyThemeColorMeta, wear, type ApplyThemeOptions, type ThemeAppearance } from "./apply";

/// Show a theme without choosing it (the picker's arrows): everything is painted, nothing is remembered. A look that
/// has to be loaded leaves the page as it is until it is here. `applyTheme` with the stored choice is the way back.
export function previewTheme(appearance: ThemeAppearance, family: string, opts: ApplyThemeOptions = {}): void {
  wear(appearance, family, opts, false, () => {
    opts.adjust?.();
    applyThemeColorMeta();
  });
}
