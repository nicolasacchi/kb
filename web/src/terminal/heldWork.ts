// Whether a part of the page holds the operator's unfinished text: nothing may take it off the page by itself.

/** Every field one can type text in. */
const TEXT_FIELD = 'textarea, input:not([type="checkbox"], [type="radio"], [type="file"], [type="hidden"])';

/**
 * A text field in `el` has the focus (empty or not), or holds text. A value the page itself put there as a
 * suggestion does not count: such a field carries `data-suggested` until it is edited.
 */
export function holdsWork(el: Element | null): boolean {
  if (el === null) return false;
  for (const field of el.querySelectorAll<HTMLInputElement | HTMLTextAreaElement>(TEXT_FIELD)) {
    if (field === document.activeElement || (field.value !== "" && !field.hasAttribute("data-suggested"))) return true;
  }
  return false;
}
