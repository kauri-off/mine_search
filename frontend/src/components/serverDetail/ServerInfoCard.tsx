import { formatAddress } from "@/utils/address";
import { Pencil } from "lucide-react";
import { cn } from "@/cn";
import type { ServerInfoResponse, OverwriteServerRequest, JoinStatus } from "@/types";
import { CopyButton, ToggleButton, StatusBlock } from "@/components";
import { PromoteToAdvanced } from "@/components/advanced/PromoteToAdvanced";
import { ServerFavicon } from "@/components/ServerFavicon";
import { useAdvancedMembership } from "@/hooks/useAdvancedQueue";
import type { ServerFlagField } from "@/constants/serverDetail";
import { JOIN_STATUSES, JOIN_STATUS_COLOR } from "@/constants/serverDetail";
import { useTranslation } from "@/i18n";
import { absoluteTime, relativeTime } from "@/utils/time";
import { loaderHint } from "@/utils/loaderEvidence";
import { ServerEditForm } from "./ServerEditForm";
import { PingControl } from "./PingControl";
import { DeleteControl } from "./DeleteControl";

function getPingColor(ping: bigint | null): string {
  if (ping === null) return "text-faint";
  const ms = Number(ping);
  if (ms < 50) return "text-green-400";
  if (ms < 100) return "text-yellow-400";
  if (ms < 200) return "text-orange-400";
  return "text-red-400";
}

function InfoRow({ label, children }: { label: string; children: React.ReactNode }) {
  return (
    <div className="flex justify-between items-center gap-2 py-1.5 border-b border-surface last:border-0">
      <dt className="text-xs text-muted shrink-0">{label}</dt>
      <dd className="text-sm text-right tabular-nums">{children}</dd>
    </div>
  );
}

interface ServerInfoCardProps {
  server: ServerInfoResponse;
  isPinging: boolean;
  isDeletePending: boolean;
  isEditing: boolean;
  isEditPending: boolean;
  editError: string | null;
  onFlagToggle: (field: ServerFlagField) => void;
  onJoinStatusChange: (status: JoinStatus) => void;
  onPing: (workerId: string, withConnection: boolean) => void;
  onDeleteConfirm: () => void;
  onEditStart: () => void;
  onEditSave: (data: OverwriteServerRequest) => void;
  onEditCancel: () => void;
}

export const ServerInfoCard = ({
  server,
  isPinging,
  isDeletePending,
  isEditing,
  isEditPending,
  editError,
  onFlagToggle,
  onJoinStatusChange,
  onPing,
  onDeleteConfirm,
  onEditStart,
  onEditSave,
  onEditCancel,
}: ServerInfoCardProps) => {
  const { t } = useTranslation();
  const membership = useAdvancedMembership();
  const address = formatAddress(server.ip, server.port);
  const loader = loaderHint(server);

  return (
    <div className="bg-panel border border-border rounded-xl p-5 space-y-4">
      <div className="flex items-start gap-3">
        <ServerFavicon src={server.favicon} size="lg" />
        <div className="min-w-0 flex-1">
          <div className="flex items-center gap-2 mb-0.5">
            <h1 className="font-mono text-base font-bold text-slate-100 break-all leading-tight">{address}</h1>
            <CopyButton text={address} label={t.card.copyAddress} />
          </div>
          <p className="text-xs text-muted truncate" title={server.version_name}>
            {server.version_name}
          </p>
          <span
            className={cn(
              "inline-block mt-1 px-2 py-0.5 rounded-md text-xs font-medium",
              server.was_online ? "bg-green-900/40 text-green-300" : "bg-surface text-faint",
            )}
          >
            {server.was_online ? t.serverInfo.statusOnline : t.serverInfo.statusOffline}
          </span>
        </div>
        <PromoteToAdvanced serverId={server.id} address={address} membership={membership(server.id)} />
        {!isEditing && (
          <button
            type="button"
            onClick={onEditStart}
            aria-label={t.serverInfo.editServer}
            title={t.serverInfo.editServer}
            className="shrink-0 p-1.5 rounded-lg text-faint hover:text-indigo-400 hover:bg-indigo-950/30"
          >
            <Pencil className="w-4 h-4" />
          </button>
        )}
      </div>

      {isEditing ? (
        <ServerEditForm server={server} isPending={isEditPending} error={editError} onSave={onEditSave} onCancel={onEditCancel} />
      ) : (
        <>
          <div>
            <dl>
              <InfoRow label={t.serverInfo.onlineCount}>
                <span className="text-slate-300">
                  {server.online} / {server.max}
                </span>
              </InfoRow>
              <InfoRow label={t.serverInfo.licensed}>
                <span className={server.license ? "text-blue-400" : "text-orange-400"}>
                  {server.license ? t.serverInfo.yes : t.serverInfo.no}
                </span>
              </InfoRow>
              <InfoRow label={t.serverInfo.loaderEvidence}>
                <span className={loader === "loaderNone" ? "text-faint" : "text-purple-400"}>
                  {t.card[loader]}
                </span>
              </InfoRow>
              <InfoRow label={t.serverInfo.modsRequired}>
                <span className={server.requires_mods ? "text-purple-400" : "text-faint"}>
                  {server.requires_mods ? t.serverInfo.yes : t.serverInfo.no}
                </span>
              </InfoRow>
              <InfoRow label={t.serverInfo.lastSeen}>
                <span className="text-slate-400 text-xs" title={absoluteTime(server.updated, t.dateFnsLocale)}>
                  {relativeTime(server.updated, t.dateFnsLocale)}
                </span>
              </InfoRow>
              <InfoRow label={t.serverInfo.ping}>
                <span className={getPingColor(server.ping)}>
                  {server.ping === null ? t.common.notAvailable : `${Number(server.ping)} ${t.serverInfo.ms}`}
                </span>
              </InfoRow>
            </dl>

            <div className="pt-3 space-y-2">
              <p className="text-xs text-muted font-medium uppercase tracking-wider mb-2">{t.serverInfo.management}</p>
              <ToggleButton label={t.serverInfo.checked} active={!!server.is_checked} onClick={() => onFlagToggle("is_checked")} />
              <ToggleButton label={t.serverInfo.crashed} active={!!server.is_crashed} onClick={() => onFlagToggle("is_crashed")} color="red" />
              <div className="pt-1">
                <p className="text-xs text-muted mb-1.5">{t.joinStatus.label}</p>
                <div className="flex flex-wrap gap-1.5">
                  {JOIN_STATUSES.map((status) => (
                    <StatusBlock
                      key={status}
                      label={t.joinStatus.values[status]}
                      active={server.join_status === status}
                      activeColor={JOIN_STATUS_COLOR[status]}
                      onClick={() => {
                        if (server.join_status !== status) onJoinStatusChange(status);
                      }}
                    />
                  ))}
                </div>
              </div>
            </div>
          </div>

          <div className="border-t border-border pt-3">
            <PingControl isPinging={isPinging} onPing={onPing} />
          </div>
          <div className="border-t border-border pt-3">
            <DeleteControl ip={address} isPending={isDeletePending} onConfirm={onDeleteConfirm} />
          </div>
        </>
      )}
    </div>
  );
};
