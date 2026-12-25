import { Icon } from "@kb/ui/icons";
import type { IconName } from "@kb/ui/iconVerbs";

/// The drawn mark of a kind or a state (`lib/slateGlyphs.ts` says which). It is
/// decoration: the caller always writes the word beside it.
export default function SlateIcon({ name }: { name: IconName }) {
  const Glyph = Icon[name];
  return <Glyph className="slate-icon" aria-hidden="true" />;
}
