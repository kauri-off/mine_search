import { useState } from "react";
import { useMutation } from "@tanstack/react-query";
import { serverApi } from "@/api/client";
import { Modal } from "@/components/Modal";
import { WorkerSelect } from "@/components/WorkerSelect";
import { useTranslation } from "@/i18n";
import { parseAddrLines } from "@/utils/address";

interface BulkImportModalProps {
  isOpen: boolean;
  onClose: () => void;
}

const BulkImportBody = () => {
  const { t } = useTranslation();
  const [text, setText] = useState("");
  const [parsed, setParsed] = useState<ReturnType<typeof parseAddrLines> | null>(null);
  const [successCount, setSuccessCount] = useState<number | null>(null);
  const [workerId, setWorkerId] = useState("");

  const importMutation = useMutation({
    mutationFn: (addrs: string[]) =>
      serverApi.addTargetList(addrs.map((addr) => ({ addr, quick: false })), workerId),
    onSuccess: (_data, addrs) => {
      setSuccessCount(addrs.length);
      setText("");
      setParsed(null);
    },
  });

  const handleParse = () => {
    setParsed(parseAddrLines(text));
    setSuccessCount(null);
    importMutation.reset();
  };

  const handleImport = () => {
    if (!parsed || parsed.valid.length === 0 || !workerId) return;
    importMutation.mutate(parsed.valid);
  };

  const hasValid = parsed !== null && parsed.valid.length > 0;

  return (
    <div className="space-y-4">
      <textarea
        autoFocus
        aria-label={t.bulkImport.title}
        spellCheck={false}
        value={text}
        onChange={(e) => {
          setText(e.target.value);
          setParsed(null);
          setSuccessCount(null);
        }}
        placeholder={t.bulkImport.placeholder}
        rows={6}
        className="w-full bg-surface border border-border rounded-lg px-3 py-2.5 text-sm text-slate-200 placeholder-faint font-mono focus:outline-none focus:ring-1 focus:ring-indigo-500 focus:border-indigo-500 resize-none transition-colors"
      />

      {parsed && (
        <div role="status" className="enter text-sm space-y-1">
          <p className="text-indigo-300">{t.feedback.bulkValid(parsed.valid.length)}</p>
          {parsed.invalidCount > 0 && <p className="text-amber-400">{t.bulkImport.invalidLines(parsed.invalidCount)}</p>}
        </div>
      )}

      {hasValid && <WorkerSelect value={workerId} onChange={setWorkerId} />}

      {successCount !== null && (
        <p role="status" className="enter text-sm text-green-400">
          {t.bulkImport.success(successCount)}
        </p>
      )}

      {importMutation.isError && (
        <p role="alert" className="enter text-sm text-red-400">
          {t.bulkImport.error}
        </p>
      )}

      <div className="flex gap-3 pt-1">
        <button
          type="button"
          onClick={handleParse}
          disabled={!text.trim()}
          className="px-4 py-2 rounded-lg text-sm font-medium bg-surface border border-border text-slate-300 hover:text-slate-100 hover:border-border-hover disabled:opacity-40 disabled:cursor-not-allowed"
        >
          {t.bulkImport.parse}
        </button>

        {hasValid && (
          <button
            type="button"
            onClick={handleImport}
            disabled={importMutation.isPending || !workerId}
            className="flex-1 px-4 py-2 rounded-lg text-sm font-medium bg-indigo-600 hover:bg-indigo-500 text-white disabled:opacity-50 disabled:cursor-not-allowed"
          >
            {importMutation.isPending ? t.bulkImport.importing : t.bulkImport.importN(parsed.valid.length)}
          </button>
        )}
      </div>
    </div>
  );
};

export const BulkImportModal = ({ isOpen, onClose }: BulkImportModalProps) => {
  const { t } = useTranslation();
  return (
    <Modal isOpen={isOpen} onClose={onClose} title={t.bulkImport.title}>
      <BulkImportBody />
    </Modal>
  );
};
