import type { Page } from "@playwright/test";

// TEMPORARY diagnostic (OMP-CONV): logs the terminal's scroll state timeline to the job log.
export async function installDiag(page: Page, label: string): Promise<void> {
  page.on("console", (m) => {
    const t = m.text();
    if (t.startsWith("DIAG ")) console.log(`[${label}] ${t}`);
  });
  page.on("request", (r) => {
    if (r.url().includes("/api/sessions/")) console.log(`[${label}] DIAG req ${r.url()}`);
  });
  page.on("response", (r) => {
    if (r.url().includes("/api/sessions/")) console.log(`[${label}] DIAG res ${r.status()} ${r.url()}`);
  });
  await page.addInitScript(() => {
    const t0 = Date.now();
    let last = "";
    let patched = false;
    setInterval(() => {
      const host = document.querySelector("[data-kb-term]") as (HTMLElement & { __kbTerm?: any }) | null;
      const vp = document.querySelector("[data-kb-term-viewport]") as HTMLElement | null;
      const el = host ?? vp;
      const term = host?.__kbTerm;
      if (term && !patched) {
        patched = true;
        for (const fn of ["scrollToBottom", "scrollLines", "scrollToLine", "scrollToTop", "reset", "resize", "clear"]) {
          const orig = term[fn]?.bind(term);
          if (!orig) continue;
          term[fn] = (...a: unknown[]) => {
            console.log(`DIAG t=${Date.now() - t0} CALL ${fn}(${a.join(",")}) vy=${term.buffer.active.viewportY} base=${term.buffer.active.baseY} :: ${new Error().stack?.split("\n").slice(2, 6).join(" | ")}`);
            return orig(...a);
          };
        }
      }
      const a = (n: string) => el?.getAttribute(n) ?? vp?.getAttribute(n) ?? "-";
      const status = document.querySelector('[data-testid="kb-term-status"]')?.textContent ?? "-";
      const toast = document.querySelector('[role="status"], .toast, [data-testid*="toast"]')?.textContent?.slice(0, 40) ?? "-";
      const r = (el ?? document.body).getBoundingClientRect();
      const b = term?.buffer?.active;
      const snap = `vy=${a("data-kb-term-vy")} base=${a("data-kb-term-base")} xvy=${b?.viewportY ?? "-"} xbase=${b?.baseY ?? "-"} rows=${term?.rows ?? "-"} off=${a("data-kb-term-offset")} resets=${a("data-kb-term-resets")} h=${Math.round(r.height)} top=${Math.round(r.top)} status=[${status}] toast=[${toast}]`;
      if (snap !== last) {
        last = snap;
        console.log(`DIAG t=${Date.now() - t0} ${snap}`);
      }
    }, 20);
  });
}
