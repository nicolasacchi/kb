// OL-C8 — kb-code's settings page: "how this instrument is set up", in one
// calm column. Top-level and repo-less (`/~settings`, a sibling of `/~inbox`).
// Read-only except what already writes today: the theme / contrast / density /
// keymap prefs are browser-local (`lib/prefs.ts`), and no new server route or
// mutation exists. Facts are label/value rows, not tiles.

import { useEffect, useState, type ReactNode } from "react";
import { LoadingRows } from "@kb/ui/LoadingRows";
import { StateCard } from "@kb/ui/StateCard";
import { KBC_THEME_FAMILIES } from "@kb/ui/themes/registry.gen";
import type { IdentityOut, RepoListEntry } from "../api/types";
import { useCommands } from "../commands/CommandRoot";
import { KBC_PRESETS, type KbcPreset } from "../commands/registry.gen";
import { ReviewCredentialSection, ReviewStoreSection } from "../components/home/ReviewStoreSection";
import LoadFailed from "../components/LoadFailed";
import MetaLine from "../components/MetaLine";
import { Icon } from "../components/iconSet";
import PageHeader from "../components/PageHeader";
import ThemePicker from "../components/ThemePicker";
import { useIdentity } from "../hooks/useIdentity";
import { useIsMobile } from "../hooks/useIsMobile";
import { useRepos } from "../hooks/useRepos";
import { effectiveIntelProviders } from "../lib/diagnostics";
import { formatCount } from "../lib/format";
import { loadKeyPreset, loadTheme, loadThemeFamily, saveKeyPreset } from "../lib/prefs";
import "../styles/home.css";
import "../styles/settings.css";

/// The kb-sibling/1 Hello fields `routes::IdentityResponse` always sends and
/// this page prints. Local (not an `api/types.ts` export: that file's hand
/// mirrors are ratcheted down, never up); optional because an older daemon
/// never sends them, and the page then omits the line rather than invent one.
type IdentityFacts = IdentityOut & {
  build_sha?: string;
  sibling_protocol?: string;
  sibling_major?: number;
  /// RFC 3339 (`IdentityResponse::started_at` is a `String`).
  started_at?: string;
};

function Row({ label, children, attr }: { label: string; children: ReactNode; attr?: string }) {
  return (
    <div className="kbc-settings__row" {...(attr ? { [attr]: true } : {})}>
      <dt>{label}</dt>
      <dd>{children}</dd>
    </div>
  );
}

/// "3d 4h" / "12m" from an RFC 3339 start; null when absent or unparseable
/// (an older daemon, or a clock we cannot trust, prints no uptime at all).
export function uptimeLabel(startedAt: string | undefined, now: number = Date.now()): string | null {
  if (!startedAt) return null;
  const t = Date.parse(startedAt);
  if (Number.isNaN(t)) return null;
  const secs = Math.max(0, Math.floor((now - t) / 1000));
  const d = Math.floor(secs / 86400);
  const h = Math.floor((secs % 86400) / 3600);
  const m = Math.floor((secs % 3600) / 60);
  if (d > 0) return `${d}d ${h}h`;
  if (h > 0) return `${h}h ${m}m`;
  return `${m}m`;
}

function headLabel(head: RepoListEntry["head"]): string {
  if (!head || head.unborn) return head?.unborn ? "no commits yet" : "unknown";
  const sha = head.sha ? head.sha.slice(0, 8) : "";
  if (head.detached) return `detached @ ${sha}`;
  return `${head.branch ?? "(no branch)"}${sha ? ` @ ${sha}` : ""}`;
}

export function AppearanceSection() {
  return (
    <section className="kbc-settings__section" data-kbc-settings-section="appearance">
      <h2 className="kbc-settings__h2 kbc-section-label">Appearance</h2>
      <p className="kbc-settings__note">Saved in this browser only.</p>
      <ThemePicker inline />
    </section>
  );
}

/// PH2-CSHELL — the phone's Appearance: one row naming the colour scheme and
/// appearance ("Nord, dark") that opens the SAME picker the NavSheet's Theme
/// cell opens, as a bottom sheet. Same section hook, same heading.
export function PhoneAppearanceSection() {
  const [family, setFamily] = useState(() => loadThemeFamily());
  const [theme, setTheme] = useState(() => loadTheme());
  const [open, setOpen] = useState(false);
  // The name the picker shows, not the id it is stored under.
  const familyName = KBC_THEME_FAMILIES.find((f) => f.family === family)?.familyName ?? family;
  useEffect(() => {
    const on = () => {
      setFamily(loadThemeFamily());
      setTheme(loadTheme());
    };
    window.addEventListener("kbc:theme.changed", on);
    return () => window.removeEventListener("kbc:theme.changed", on);
  }, []);
  return (
    <section className="kbc-settings__section" data-kbc-settings-section="appearance">
      <h2 className="kbc-settings__h2 kbc-section-label">Appearance</h2>
      <button
        type="button"
        className="kbc-settings__approw"
        data-kbc-settings-appearance-row
        aria-haspopup="dialog"
        aria-expanded={open}
        onClick={() => setOpen(true)}
      >
        <span className="kbc-settings__approw-value">{`${familyName}, ${theme}`}</span>
        <Icon.Chevron aria-hidden />
      </button>
      <p className="kbc-settings__note">Saved in this browser only.</p>
      {open && <ThemePicker asSheet onClose={() => setOpen(false)} />}
    </section>
  );
}

export function KeyboardSection({
  onPreset,
  onShowHelp,
}: {
  onPreset?: (p: KbcPreset) => void;
  onShowHelp?: () => void;
}) {
  const [preset, setPreset] = useState<KbcPreset>(() => loadKeyPreset());
  return (
    <section className="kbc-settings__section" data-kbc-settings-section="keyboard">
      <h2 className="kbc-settings__h2 kbc-section-label">Keyboard</h2>
      <dl className="kbc-settings__rows">
        <Row label="Keymap profile">
          <span className="kbc-settings__seg" role="group" aria-label="keymap profile">
            {KBC_PRESETS.map((p) => (
              <button
                key={p.id}
                type="button"
                className="kbc-settings__segbtn"
                data-kbc-settings-preset={p.id}
                aria-pressed={preset === p.id}
                onClick={() => {
                  setPreset(p.id as KbcPreset);
                  saveKeyPreset(p.id as KbcPreset);
                  onPreset?.(p.id as KbcPreset);
                }}
              >
                {p.title}
              </button>
            ))}
          </span>
        </Row>
        <Row label="Reference">
          <button
            type="button"
            className="kbc-settings__link"
            data-kbc-settings-keys
            onClick={() => onShowHelp?.()}
          >
            Show all keys (<kbd>?</kbd>)
          </button>
        </Row>
      </dl>
    </section>
  );
}

/// PH2-CSHELL — a phone has no physical keyboard to configure: the section is
/// not rendered under `useIsMobile()` (TSX, not CSS: a coarse-pointer viewport
/// wider than the phone breakpoint keeps it).
export function KeyboardGate({
  isMobile,
  onPreset,
  onShowHelp,
}: {
  isMobile: boolean;
  onPreset?: (p: KbcPreset) => void;
  onShowHelp?: () => void;
}) {
  if (isMobile) return null;
  return <KeyboardSection onPreset={onPreset} onShowHelp={onShowHelp} />;
}

export function RepositoriesSection({
  repos,
  loading,
  error,
  onRetry = () => {},
}: {
  repos: RepoListEntry[];
  loading?: boolean;
  error?: Error | null;
  onRetry?: () => void;
}) {
  return (
    <section className="kbc-settings__section" data-kbc-settings-section="repositories">
      <h2 className="kbc-settings__h2 kbc-section-label">Repositories</h2>
      {error && (
        <LoadFailed what="the repos" error={error} onRetry={onRetry} stale={repos.length > 0} headingLevel={3} />
      )}
      {loading ? (
        <LoadingRows rows={5} rowHeight="32px" label="Loading the repos" />
      ) : error && repos.length === 0 ? null : repos.length === 0 ? (
        <p className="kbc-settings__note">
          No repos configured. Add one under <code>[[repos]]</code> in <code>kb-code.toml</code>.
        </p>
      ) : (
        repos.map((r) => {
          const providers = effectiveIntelProviders(r);
          return (
            <div key={r.name} className="kbc-settings__repo" data-kbc-settings-repo={r.name}>
              <h3 className="kbc-settings__h3">{r.name}</h3>
              <dl className="kbc-settings__rows">
                <Row label="Path">
                  <code>{r.path}</code>
                </Row>
                <Row label="Indexed">
                  {formatCount(r.file_count)} files · {formatCount(r.symbol_count)} symbols
                </Row>
                <Row label="HEAD">{headLabel(r.head)}</Row>
                <Row label="Watcher">{r.watcher}</Row>
                <Row label="Intel providers">
                  {providers.length === 0
                    ? "none"
                    : providers
                        .map(
                          (p) =>
                            `${p.provider}${p.langs.length ? ` (${p.langs.join(", ")})` : ""} · ${
                              p.alive ? "running" : "not running"
                            }`,
                        )
                        .join("; ")}
                </Row>
              </dl>
              {r.catching_up && (
                <StateCard
                  size="inline"
                  kind="degraded"
                  title="Indexing the mirror…"
                  reason="Search results may be incomplete until it settles."
                />
              )}
            </div>
          );
        })
      )}
    </section>
  );
}

export function ReviewStoreBlock({
  repos,
  remote,
}: {
  repos: RepoListEntry[];
  remote: boolean | undefined;
}) {
  return (
    <section className="kbc-settings__section" data-kbc-settings-section="review-store">
      <h2 className="kbc-settings__h2 kbc-section-label">Review store</h2>
      {/* `remote_mutations` is optional on the wire: only rendered when the
          daemon actually reports it, never a fabricated "off". */}
      {remote !== undefined && (
        <p className="kbc-settings__line" data-kbc-home-remote-mutations={remote}>
          Remote review mutations: {remote ? "on" : "off"}
        </p>
      )}
      {repos.map((r) => (
        <div key={r.name} className="kbc-settings__repo" data-kbc-home-status-repo={r.name}>
          <h3 className="kbc-settings__h3">{r.name}</h3>
          <ReviewStoreSection repo={r.name} />
          <ReviewCredentialSection repo={r.name} />
        </div>
      ))}
    </section>
  );
}

export function SiblingSection({ identity }: { identity: IdentityOut | undefined }) {
  const enabled = identity?.kb_daemon_enabled;
  const url = identity?.kb_public_url;
  return (
    <section className="kbc-settings__section" data-kbc-settings-section="sibling">
      <h2 className="kbc-settings__h2 kbc-section-label">Sibling</h2>
      {!identity ? (
        <p className="kbc-settings__note">The daemon has not reported its identity yet.</p>
      ) : (
        <dl className="kbc-settings__rows">
          <Row label="kb daemon" attr="data-kbc-settings-kb-link">
            {enabled === undefined
              ? "not reported by this daemon"
              : enabled
                ? "linked"
                : "not configured"}
          </Row>
          {url !== undefined && (
            <Row label="kb public URL">{url === "" ? "none" : <code>{url}</code>}</Row>
          )}
        </dl>
      )}
    </section>
  );
}

export default function Settings() {
  const identity = useIdentity();
  const repos = useRepos();
  const bus = useCommands();
  const isMobile = useIsMobile();
  const list = repos.data?.repos ?? [];
  const id: IdentityFacts | undefined = identity.data;
  // The sections below the repositories wait for them: drawn earlier they
  // jumped down by a repo's height, and said "not reported" for a moment.
  const settled = !repos.isLoading && !identity.isLoading;
  return (
    <main className="kbc-settings kbc-page kbc-page--narrow" id="main" data-kbc-settings>
      {/* DK-CODE-A — desktop drops the lede (it restates the title); the phone keeps it. */}
      <PageHeader
        size="title"
        title="Settings"
        lede={isMobile ? "How this instrument is set up." : undefined}
      />
      <MetaLine
        className="kbc-settings__version"
        items={[
          identity.isLoading && <span aria-hidden="true">{"\u00a0"}</span>,
          id && <span data-kbc-settings-version>kb-code {id.version}</span>,
          id?.build_sha && <span>build {id.build_sha.slice(0, 8)}</span>,
          id?.sibling_protocol && (
            <span>
              {id.sibling_protocol}
              {id.sibling_major !== undefined ? ` v${id.sibling_major}` : ""}
            </span>
          ),
          uptimeLabel(id?.started_at) && <span>up {uptimeLabel(id?.started_at)}</span>,
        ]}
      />
      {isMobile ? <PhoneAppearanceSection /> : <AppearanceSection />}
      <KeyboardGate
        isMobile={isMobile}
        onPreset={(p) => bus.setPreset(p)}
        onShowHelp={() => bus.run("help.keys")}
      />
      <RepositoriesSection
        repos={list}
        loading={repos.isLoading}
        error={(repos.error as Error | null) ?? null}
        onRetry={() => void repos.refetch()}
      />
      {settled && <ReviewStoreBlock repos={list} remote={id?.remote_mutations} />}
      {settled && <SiblingSection identity={id} />}
    </main>
  );
}
