import { memo } from "react";
import { Link } from "react-router-dom";
import { cn } from "@/cn";
import type { ServerInfoResponse } from "@/types";
import { useTranslation } from "@/i18n";
import { CopyButton } from "@/components";
import { PromoteToAdvanced } from "@/components/advanced/PromoteToAdvanced";
import { ChatHtml } from "@/components/ChatHtml";
import { ServerFavicon } from "@/components/ServerFavicon";
import type { AdvancedMembership } from "@/hooks/useAdvancedQueue";
import type { Density } from "@/hooks/useDensity";
import { formatAddress, serverPath } from "@/utils/address";
import { absoluteTime, relativeTime } from "@/utils/time";
import { loaderHint } from "@/utils/loaderEvidence";

function getPingBadgeClass(ping: bigint | null): string {
  if (ping === null) return "bg-surface text-faint";
  const ms = Number(ping);
  if (ms < 50) return "bg-green-900/40 text-green-300";
  if (ms < 100) return "bg-yellow-900/40 text-yellow-300";
  if (ms < 200) return "bg-orange-900/40 text-orange-300";
  return "bg-red-900/40 text-red-300";
}

const chip = "px-2 py-0.5 rounded-md text-xs whitespace-nowrap";
const neutralChip = `${chip} bg-surface text-slate-400 border border-border max-w-40 truncate`;

interface ServerCardProps {
  server: ServerInfoResponse;
  density: Density;
  membership: AdvancedMembership;
}

export const SkeletonCard = () => (
  <div className="p-4 bg-panel border border-border rounded-xl animate-pulse">
    <div className="flex justify-between items-start mb-3">
      <div className="flex items-center gap-2.5 min-w-0">
        <div className="w-8 h-8 rounded shrink-0 bg-surface" />
        <div className="h-4 w-32 bg-surface rounded" />
      </div>
      <div className="w-2.5 h-2.5 rounded-full shrink-0 mt-1 bg-surface" />
    </div>
    <div className="bg-app-elevated rounded-lg h-14 mb-3" />
    <div className="flex justify-between items-center">
      <div className="flex gap-1.5">
        <div className="h-5 w-16 bg-surface rounded-md" />
        <div className="h-5 w-20 bg-surface rounded-md" />
      </div>
      <div className="h-3 w-16 bg-surface rounded" />
    </div>
  </div>
);

export const ServerCard = memo(({ server, density, membership }: ServerCardProps) => {
  const { t } = useTranslation();
  const compact = density === "compact";
  const address = formatAddress(server.ip, server.port);
  const status = server.was_online ? t.serverInfo.statusOnline : t.serverInfo.statusOffline;
  const ping = server.ping === null ? t.common.notAvailable : `${Number(server.ping)} ${t.serverInfo.ms}`;
  const loader = loaderHint(server);

  return (
    <div
      className={cn(
        "group relative bg-panel border border-border rounded-xl transition-colors duration-150 hover:border-indigo-500/60",
        compact ? "p-3" : "p-4",
      )}
    >
      <div className={cn("flex flex-wrap items-start gap-2", compact ? "mb-2" : "mb-3")}>
        <div className="flex min-w-0 max-w-full items-center gap-2.5">
          <ServerFavicon src={server.favicon} size="sm" />
          <h3 className="min-w-0 wrap-anywhere font-mono text-sm font-semibold text-slate-200">
            <Link
              to={serverPath(server.id)}
              className="after:absolute after:inset-0 after:rounded-xl focus:outline-none focus-visible:after:outline-2 focus-visible:after:outline-indigo-400"
            >
              {address}
            </Link>
          </h3>
        </div>
        <div className="ml-auto flex min-w-0 max-w-full flex-wrap items-center justify-end gap-2">
          <CopyButton
            text={address}
            label={t.card.copyAddress}
            className="z-10 pointer-fine:opacity-0 pointer-fine:group-hover:opacity-100 pointer-fine:focus-visible:opacity-100"
          />
          <PromoteToAdvanced serverId={server.id} address={address} membership={membership} className="z-10" />
          <span className={cn("min-w-0 wrap-anywhere px-1.5 py-0.5 rounded text-xs font-mono tabular-nums", getPingBadgeClass(server.ping))}>
            {ping}
          </span>
          <span
            role="img"
            aria-label={status}
            title={status}
            className={cn("w-2.5 h-2.5 shrink-0 rounded-full", server.was_online ? "bg-green-400" : "bg-slate-600")}
          />
        </div>
      </div>

      {!compact && (
        <ChatHtml
          html={server.description_html}
          className="bg-app-elevated px-2.5 py-2 rounded-lg mb-3 h-14 overflow-hidden text-xs leading-relaxed line-clamp-2"
        />
      )}

      <div className="flex justify-between items-center gap-2">
        <div className="flex gap-1.5 flex-wrap min-w-0">
          <span className={neutralChip} title={server.version_name}>
            {server.version_name}
          </span>
          <span className={cn(neutralChip, "tabular-nums")}>
            {server.online}/{server.max}
          </span>
          {loader !== "loaderNone" && (
            <span className={`${chip} bg-purple-950/40 text-purple-300 border border-purple-800/30`}>{t.card[loader]}</span>
          )}
          {!server.license && (
            <span className={`${chip} bg-orange-950/40 text-orange-300 border border-orange-800/30`}>{t.card.cracked}</span>
          )}
        </div>
        <span className="text-xs text-faint whitespace-nowrap shrink-0" title={absoluteTime(server.updated, t.dateFnsLocale)}>
          {relativeTime(server.updated, t.dateFnsLocale)}
        </span>
      </div>
    </div>
  );
});
