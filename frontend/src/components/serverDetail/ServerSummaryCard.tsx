import { useId } from "react";
import { ErrorState, Spinner } from "@/components";
import { AdvancedLoginOutcome as Entry, AdvancedWhitelistEvidence as Whitelist, type ServerSummary } from "@/gen/api_pb";
import { useTranslation } from "@/i18n";
import { absoluteTime } from "@/utils/time";

interface ServerSummaryCardProps {
  summary: ServerSummary | undefined;
  isLoading: boolean;
  isError: boolean;
  onRetry: () => void;
}

const resultColors = {
  positive: "bg-emerald-950/60 text-emerald-300",
  caution: "bg-amber-950/60 text-amber-300",
  refused: "bg-red-950/60 text-red-300",
  neutral: "bg-surface text-slate-300",
};

type ResultTone = keyof typeof resultColors;

const entryTones: Partial<Record<Entry, ResultTone>> = {
  [Entry.ENTERED_PLAY]: "positive",
  [Entry.AUTHENTICATION_REQUIRED]: "caution",
  [Entry.PROFILE_ONLY]: "caution",
  [Entry.REFUSED]: "refused",
};

const whitelistTones: Partial<Record<Whitelist, ResultTone>> = {
  [Whitelist.FRESH_PROFILE_ENTERED]: "positive",
  [Whitelist.KNOWN_ENTERED_FRESH_REFUSED]: "caution",
};

function SummaryMetric({ label, value, tone }: { label: string; value: string; tone?: ResultTone }) {
  return (
    <div>
      <dt className="text-xs text-muted">{label}</dt>
      <dd className="mt-1 text-sm text-slate-200 tabular-nums">
        {tone ? (
          <span className={`inline-block rounded-md px-2 py-1 text-xs font-medium ${resultColors[tone]}`}>{value}</span>
        ) : value}
      </dd>
    </div>
  );
}

export const ServerSummaryCard = ({ summary, isLoading, isError, onRetry }: ServerSummaryCardProps) => {
  const { t, lang } = useTranslation();
  const labels = t.serverSummary;
  const headingId = useId();
  const probe = t.advancedPing;
  const whitelist = {
    [Whitelist.UNKNOWN]: probe.unknown,
    [Whitelist.KNOWN_ENTERED_FRESH_REFUSED]: probe.differentProfileOutcomes,
    [Whitelist.FRESH_PROFILE_ENTERED]: probe.secondProfileEntered,
  };
  const formatTime = (value?: string) =>
    absoluteTime(value ?? "", t.dateFnsLocale) || t.common.notAvailable;

  return (
    <section aria-labelledby={headingId} className="bg-panel border border-border rounded-xl p-5 space-y-4">
      <h2 id={headingId} className="text-sm font-semibold text-slate-300">{labels.title}</h2>
      {isLoading && <div className="flex justify-center py-4"><Spinner className="w-5 h-5" /></div>}
      {isError && <ErrorState compact message={labels.error} onRetry={onRetry} />}
      {summary && (
        <>
          <dl className="grid grid-cols-2 sm:grid-cols-3 gap-3">
            <SummaryMetric label={labels.firstSeen} value={formatTime(summary.firstSeen)} />
            <SummaryMetric label={labels.knownPlayers} value={summary.knownPlayers.toLocaleString(lang)} />
            <SummaryMetric label={labels.adminPlayers} value={summary.adminPlayers.toLocaleString(lang)} />
          </dl>
          {summary.advancedPing && (
            <dl className="border-t border-border pt-3 grid grid-cols-2 gap-3">
              <SummaryMetric
                label={probe.vanilla}
                value={probe.outcomes[summary.advancedPing.vanillaEntry] ?? probe.unknown}
                tone={entryTones[summary.advancedPing.vanillaEntry] ?? "neutral"}
              />
              <SummaryMetric
                label={probe.whitelist}
                value={whitelist[summary.advancedPing.whitelistEvidence] ?? probe.unknown}
                tone={whitelistTones[summary.advancedPing.whitelistEvidence] ?? "neutral"}
              />
            </dl>
          )}
          {summary.samples === 0n ? (
            <p className="border-t border-border pt-3 text-sm text-faint">{t.feedback.historyEmpty}</p>
          ) : (
            <dl className="border-t border-border pt-3 grid grid-cols-2 sm:grid-cols-3 gap-3">
              <SummaryMetric label={labels.peakOnline} value={summary.peakOnline.toLocaleString(lang)} />
              <SummaryMetric label={labels.averageOnline} value={summary.avgOnline.toLocaleString(lang, { maximumFractionDigits: 2 })} />
              <SummaryMetric label={labels.samples} value={summary.samples.toLocaleString(lang)} />
              <SummaryMetric label={labels.firstSample} value={formatTime(summary.firstSampleAt)} />
              <SummaryMetric label={labels.lastSample} value={formatTime(summary.lastSampleAt)} />
            </dl>
          )}
        </>
      )}
    </section>
  );
};
