import { Modal } from "./Modal";
import { useTranslation } from "@/i18n";

interface ConfirmDialogProps {
  isOpen: boolean;
  title: string;
  onClose: () => void;
  onConfirm: () => void;
}

export const ConfirmDialog = ({ isOpen, title, onClose, onConfirm }: ConfirmDialogProps) => {
  const { t } = useTranslation();
  return (
    <Modal isOpen={isOpen} onClose={onClose} title={title}>
      <div className="flex gap-3">
        <button
          type="button"
          onClick={onClose}
          className="flex-1 px-4 py-2 rounded-lg text-sm font-medium bg-surface border border-border text-slate-300 hover:border-border-hover"
        >
          {t.common.cancel}
        </button>
        <button
          type="button"
          onClick={() => {
            onClose();
            onConfirm();
          }}
          className="flex-1 px-4 py-2 rounded-lg text-sm font-medium bg-indigo-600 hover:bg-indigo-500 text-white"
        >
          {t.common.confirm}
        </button>
      </div>
    </Modal>
  );
};
