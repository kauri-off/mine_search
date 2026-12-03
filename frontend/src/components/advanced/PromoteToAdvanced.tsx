import { useMutation, useQueryClient } from "@tanstack/react-query";
import { Code } from "@connectrpc/connect";
import { FlaskConical } from "lucide-react";
import { toast } from "sonner";
import { advancedApi, errorCode } from "@/api/client";
import { cn } from "@/cn";
import { Spinner } from "@/components";
import { useTranslation } from "@/i18n";

export const PromoteToAdvanced = ({ serverId, address, className }: {
  serverId: number;
  address: string;
  className?: string;
}) => {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const promotion = useMutation({
    mutationFn: advancedApi.promote,
    onSuccess: () => {
      void queryClient.invalidateQueries({ queryKey: ["advanced"] });
      toast.success(t.advanced.promoted);
    },
    onError: (error) => toast.error(errorCode(error) === Code.Unimplemented
      ? t.advanced.panelUnsupported
      : t.advanced.promoteError),
  });
  const label = promotion.isPending ? t.advanced.promoting : t.advanced.promote;

  return (
    <button
      type="button"
      aria-label={`${label} · ${address}`}
      title={label}
      disabled={promotion.isPending}
      onClick={() => promotion.mutate(serverId)}
      className={cn("relative shrink-0 rounded-lg p-1.5 text-faint hover:text-indigo-400 hover:bg-indigo-950/30", className)}
    >
      {promotion.isPending ? <Spinner className="w-4 h-4" /> : <FlaskConical className="w-4 h-4" aria-hidden="true" />}
    </button>
  );
};
