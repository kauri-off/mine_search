import { useId, useState } from "react";
import { useMutation } from "@tanstack/react-query";
import { Plus } from "lucide-react";
import { toast } from "sonner";
import { serverApi } from "@/api/client";
import { Modal } from "@/components/Modal";
import { WorkerSelect } from "@/components/WorkerSelect";
import { useTranslation } from "@/i18n";
import { isValidAddr } from "@/utils/address";

interface AddTargetFormProps {
  isOpen: boolean;
  onClose: () => void;
}

const AddTargetBody = ({ onClose }: { onClose: () => void }) => {
  const { t } = useTranslation();
  const errorId = useId();
  const [ip, setIp] = useState("");
  const [workerId, setWorkerId] = useState("");
  const [formatError, setFormatError] = useState(false);

  const mutation = useMutation({
    mutationFn: (addr: string) => serverApi.addTarget({ addr, quick: true }, workerId),
    onSuccess: () => {
      toast.success(t.feedback.targetQueued);
      onClose();
    },
  });

  const handleSubmit = (e: React.FormEvent) => {
    e.preventDefault();
    const trimmed = ip.trim();
    if (!isValidAddr(trimmed)) {
      setFormatError(true);
      return;
    }
    mutation.mutate(trimmed);
  };

  return (
    <form onSubmit={handleSubmit} className="space-y-4">
      <input
        type="text"
        autoFocus
        inputMode="decimal"
        autoComplete="off"
        spellCheck={false}
        aria-label={t.addIp.label}
        aria-invalid={formatError}
        aria-describedby={formatError ? errorId : undefined}
        value={ip}
        onChange={(e) => {
          setIp(e.target.value);
          setFormatError(false);
        }}
        placeholder="192.168.1.1:25565"
        className="w-full bg-surface border border-border rounded-lg px-3 py-2.5 text-sm text-slate-200 placeholder-faint font-mono focus:outline-none focus:ring-1 focus:ring-indigo-500 focus:border-indigo-500 transition-colors"
      />

      {formatError && (
        <p id={errorId} role="alert" className="enter text-xs text-amber-400">
          {t.addIp.invalidFormat}
        </p>
      )}
      {mutation.isError && (
        <p role="alert" className="enter text-xs text-red-400">
          {t.addIp.error}
        </p>
      )}

      <WorkerSelect value={workerId} onChange={setWorkerId} />

      <button
        type="submit"
        disabled={mutation.isPending || !ip.trim() || !workerId}
        className="w-full flex items-center justify-center gap-2 px-4 py-2.5 rounded-lg text-sm font-medium bg-indigo-600 hover:bg-indigo-500 text-white disabled:opacity-50 disabled:cursor-not-allowed"
      >
        <Plus className="w-4 h-4" />
        {mutation.isPending ? t.addIp.adding : t.addIp.add}
      </button>
    </form>
  );
};

export const AddTargetForm = ({ isOpen, onClose }: AddTargetFormProps) => {
  const { t } = useTranslation();
  return (
    <Modal isOpen={isOpen} onClose={onClose} title={t.dashboard.addTarget}>
      <AddTargetBody onClose={onClose} />
    </Modal>
  );
};
