// POLISH-WEB - the one-time "long-press an icon to see its name" toast. `IconBtn.onHint` fires it once per
// browser (`takeLongPressHint`), on the first long press only; the phone reader bar and the phone comments
// head pass it so a first-time phone reader learns the gesture. Toast only: no markup.
import { toast } from "./toast";

export const ICON_HINT_MESSAGE = "Long-press an icon to see its name again";

export function showIconHint(): void {
  toast.info(ICON_HINT_MESSAGE);
}
