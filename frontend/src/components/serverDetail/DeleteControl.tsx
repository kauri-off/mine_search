import { useState } from "react";
import { Trash2 } from "lucide-react";
import { useTranslation } from "@/i18n";

interface DeleteControlProps {
  ip: string;
  isPending: boolean;
  onConfirm: () => void;
}

export const DeleteControl = ({ ip, isPending, onConfirm }: DeleteControlProps) => {
  const { t } = useTranslation();
  const [confirming, setConfirming] = useState(false);

  if (!confirming) {
    return (
      <button
        type="button"
        onClick={() => setConfirming(true)}
        className="w-full py-2 px-3 rounded-lg text-sm font-medium bg-surface hover:bg-red-950/40 text-faint hover:text-red-400 border border-border hover:border-red-800/30 flex items-center justify-center gap-2"
      >
        <Trash2 className="w-4 h-4" />
        {t.serverInfo.deleteServer}
      </button>
    );
  }

  return (
    <div className="enter space-y-2">
      <p className="text-xs text-red-400 text-center font-medium break-all">{t.serverInfo.deleteConfirm(ip)}</p>
      <p className="text-xs text-faint text-center">{t.serverInfo.deleteWarning}</p>
      <div className="flex gap-2">
        <button
          type="button"
          onClick={() => setConfirming(false)}
          disabled={isPending}
          className="flex-1 py-1.5 rounded-lg text-xs font-medium bg-surface border border-border text-slate-400 hover:text-slate-200 disabled:opacity-50"
        >
          {t.serverInfo.cancel}
        </button>
        <button
          type="button"
          onClick={onConfirm}
          disabled={isPending}
          className="flex-1 py-1.5 rounded-lg text-xs font-medium bg-red-600 hover:bg-red-500 text-white disabled:opacity-50"
        >
          {isPending ? t.serverInfo.deleting : t.serverInfo.confirm}
        </button>
      </div>
    </div>
  );
};
