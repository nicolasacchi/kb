import type { KbSummary } from "../../api/generated/KbSummary";
import { trimBase } from "../../api/doclens";
import { httpCodeUrl } from "../../lib/codeDoors";

/** The kb-code daemons the kbs name (`[kb.*] code_url`), each once. Mostly it is one for all of them. */
export function httpCodeUrls(kbs: readonly Pick<KbSummary, "code_url">[] | undefined): string[] {
  const urls = (kbs ?? []).map((k) => httpCodeUrl(k.code_url)).filter((u) => u !== null);
  return [...new Set(urls.map(trimBase))].sort();
}
