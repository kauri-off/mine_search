import { AdvancedLoginOutcome as Outcome, AdvancedWhitelistEvidence as Whitelist, type AdvancedCheck } from "@/gen/api_pb";
import { useTranslation } from "@/i18n";
import { absoluteTime } from "@/utils/time";

export const AdvancedChecks = ({ checks }: { checks: AdvancedCheck[] }) => {
  const { t } = useTranslation();
  const a = t.advanced;
  if (checks.length === 0) return <p className="text-sm text-faint">{a.noChecks}</p>;

  const recentChecks = [...checks]
    .sort((left, right) => Date.parse(right.checkedAt) - Date.parse(left.checkedAt))
    .slice(0, 5);
  const headings = [a.checkedAt, t.serverInfo.protocol, a.availability, a.knownProfile, a.freshProfile, a.vanilla, a.whitelist];
  const whitelistLabels = {
    [Whitelist.UNKNOWN]: a.unknown,
    [Whitelist.KNOWN_ENTERED_FRESH_REFUSED]: a.possibleWhitelist,
    [Whitelist.FRESH_PROFILE_ENTERED]: a.freshEntered,
  };
  return (
    <div className="overflow-x-auto">
      <table className="w-full text-left text-sm">
        <caption className="sr-only">{a.recentChecks}</caption>
        <thead>
          <tr className="border-b border-border text-muted">
            {headings.map((label) => <th key={label} scope="col" className="pr-4 pb-2 text-xs font-medium">{label}</th>)}
          </tr>
        </thead>
        <tbody>
          {recentChecks.map(({ checkedAt, protocol, knownProfile, freshProfile, whitelistEvidence }, index) => {
            const outcomes = [knownProfile, freshProfile];
            const entered = outcomes.includes(Outcome.ENTERED_PLAY);
            const allRefused = outcomes.every((outcome) => outcome === Outcome.REFUSED);
            const unavailable = outcomes.includes(Outcome.UNAVAILABLE);
            const responded = outcomes.some((outcome) =>
              outcome === Outcome.ENTERED_PLAY || outcome === Outcome.REFUSED ||
              outcome === Outcome.AUTHENTICATION_REQUIRED || outcome === Outcome.PROFILE_ONLY);
            const availability = unavailable
              ? responded ? a.partiallyUnavailable : a.unavailable
              : responded ? a.responded : a.unknown;
            return (
              <tr key={`${checkedAt}-${index}`} className="border-b border-surface last:border-0 [&>td]:py-2 [&>td]:pr-4">
                <td className="whitespace-nowrap">
                  <time dateTime={checkedAt}>{absoluteTime(checkedAt, t.dateFnsLocale) || t.common.notAvailable}</time>
                </td>
                <td className="font-mono">{protocol ?? t.common.notAvailable}</td>
                <td>{availability}</td>
                <td>{a.outcomes[knownProfile] ?? a.unknown}</td>
                <td>{a.outcomes[freshProfile] ?? a.unknown}</td>
                <td>{entered ? a.vanillaCompatible : allRefused ? a.outcomes[Outcome.REFUSED] : a.unknown}</td>
                <td>{whitelistLabels[whitelistEvidence] ?? a.unknown}</td>
              </tr>
            );
          })}
        </tbody>
      </table>
    </div>
  );
};
