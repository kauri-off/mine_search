import { useIsMutating, useMutation, useQueryClient } from "@tanstack/react-query";
import { Code } from "@connectrpc/connect";
import { FlaskConical } from "lucide-react";
import { toast } from "sonner";
import { advancedApi, errorCode } from "@/api/client";
import { cn } from "@/cn";
import { Spinner } from "@/components";
import { advancedQueueOptions, updateAdvancedMembership, type AdvancedMembership } from "@/hooks/useAdvancedQueue";
import { useTranslation } from "@/i18n";

export const PromoteToAdvanced = ({ serverId, address, membership, className }: {
  serverId: number;
  address: string;
  membership: AdvancedMembership;
  className?: string;
}) => {
  const { t } = useTranslation();
  const a = t.advanced;
  const queryClient = useQueryClient();
  const mutationKey = ["promoteToAdvanced", serverId];
  const mutationFilter = { mutationKey, exact: true };
  const isPromoting = useIsMutating(mutationFilter) > 0;
  const promotion = useMutation({
    mutationKey,
    mutationFn: advancedApi.promote,
    onSuccess: (_, id) => {
      toast.success(a.promoted);
      return updateAdvancedMembership(queryClient, id, true);
    },
    onError: (error) => toast.error(errorCode(error) === Code.Unimplemented
      ? a.panelUnsupported
      : a.promoteError),
  });

  if (membership === "queued") {
    return (
      <span className={cn("pointer-events-none shrink-0 whitespace-nowrap rounded-md bg-indigo-950/40 px-2 py-0.5 text-xs font-medium text-indigo-300", className)}>
        {a.inQueue}
      </span>
    );
  }

  const busy = isPromoting || membership === "loading";
  const label = isPromoting ? a.promoting : busy ? t.common.loading : a.promote;

  return (
    <button
      type="button"
      aria-label={`${label} · ${address}`}
      title={label}
      disabled={busy}
      onClick={() => {
        if (queryClient.isMutating(mutationFilter) > 0 ||
            queryClient.getQueryData(advancedQueueOptions.queryKey)?.serverIds.has(serverId)) return;
        promotion.mutate(serverId);
      }}
      className={cn("relative shrink-0 rounded-lg p-1.5 text-faint enabled:hover:text-indigo-400 enabled:hover:bg-indigo-950/30", className)}
    >
      {busy ? <Spinner className="w-4 h-4" /> : <FlaskConical className="w-4 h-4" aria-hidden="true" />}
    </button>
  );
};
