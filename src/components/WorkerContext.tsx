import type { SessionDetail } from "../types";

// The input-side token breakdown is provider telemetry, not proof of a KV
// cache hit or an estimate of what a separate clean request would have cost.
export function WorkerContext({
  detail, parentId, sourceTitle, onOpenSource, onOpenParent,
  expanded, onToggle, busy, searching, onBoundary,
}: {
  detail: SessionDetail;
  parentId?: string | null;
  sourceTitle?: string;
  onOpenSource?: () => void;
  onOpenParent?: () => void;
  expanded: boolean;
  onToggle: () => void;
  busy: boolean;
  searching: boolean;
  onBoundary?: () => void;
}) {
  const { fork, stats, page } = detail;
  const inherited = page?.inheritedEntries ?? fork?.inheritedEntryCount ?? 0;
  const first = stats.firstRequest;
  const total = first ? first.input + first.cacheRead + first.cacheWrite : 0;
  const sample = fork ? "First new request after the fork." : "First request in this worker session.";
  const cacheHint = first && total
    ? [
        sample,
        `Prompt tokens: ${first.input} input + ${first.cacheWrite} cache write + ${first.cacheRead} cache read.`,
        first.cacheRead === 0
          ? "Pi logged zero cache reads. The provider may have omitted the count."
          : "The percentage is a share of tokens, not a hit rate or cost saving.",
      ].join(" ")
    : `${sample} No usable prompt breakdown in the log. Later requests are not substituted.`;
  const parent = parentId ?? fork?.parentSessionId;
  const source = fork && [fork.sourceSessionId, fork.sourceTaskId, fork.sourceEntryId].filter(Boolean).join(" · ");
  return <div className="worker-context">
    {fork && <button type="button" className="fork-toggle" disabled={busy || searching || !inherited}
      aria-expanded={expanded} onClick={onToggle}
      title={searching ? "Full-history search includes inherited entries." : "Toggle copied history. This does not change the session or model context."}>
      {expanded ? "▾" : "▸"} Fork · {inherited.toLocaleString()} inherited
    </button>}
    {onBoundary && <button type="button" disabled={busy} onClick={onBoundary}>Jump to fork point</button>}
    {parent && <button type="button" disabled={!onOpenParent} onClick={onOpenParent}
      title={onOpenParent ? parent : "Parent unavailable in this project · " + parent}>
      Parent · {parent.slice(0, 8)}{onOpenParent && " ↗"}
    </button>}
    {fork && <button type="button" className="worker-source" disabled={!onOpenSource} onClick={onOpenSource}
      title={(onOpenSource ? "Open source · " : "Source unavailable or ambiguous in this project · ") + source}>
      Source · {sourceTitle || fork.sourceSessionId.slice(0, 8)}{fork.sourceEntryId && " / " + fork.sourceEntryId.slice(0, 8)}{onOpenSource && " ↗"}
    </button>}
    <span className="worker-cache" title={cacheHint}>
      First request · {first && total
        ? <>Cache read <b>{first.cacheRead.toLocaleString()}</b> / {total.toLocaleString()} ({(100 * first.cacheRead / total).toFixed(1)}%)</>
        : "Cache data unavailable"}
    </span>
  </div>;
}
