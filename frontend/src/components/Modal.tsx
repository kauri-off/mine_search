import { Dialog, DialogBackdrop, DialogPanel, DialogTitle } from "@headlessui/react";
import { X } from "lucide-react";
import { useTranslation } from "@/i18n";

interface ModalProps {
  isOpen: boolean;
  onClose: () => void;
  title: string;
  children: React.ReactNode;
}

export const Modal = ({ isOpen, onClose, title, children }: ModalProps) => {
  const { t } = useTranslation();
  return (
    <Dialog open={isOpen} onClose={onClose} className="relative z-50">
      <DialogBackdrop transition className="overlay-fade fixed inset-0 bg-black/60" />
      <div className="fixed inset-0 flex items-center justify-center p-4">
        <DialogPanel
          transition
          className="modal-panel relative w-full max-w-lg bg-panel border border-border rounded-2xl shadow-2xl shadow-black/60 flex flex-col max-h-[90dvh]"
        >
          <div className="flex items-center justify-between px-6 py-4 border-b border-border">
            <DialogTitle className="text-base font-semibold text-slate-100">{title}</DialogTitle>
            <button
              type="button"
              onClick={onClose}
              className="p-1.5 rounded-lg text-slate-400 hover:text-slate-200 hover:bg-white/5"
              aria-label={t.common.close}
            >
              <X className="w-4 h-4" />
            </button>
          </div>
          <div className="flex-1 overflow-y-auto overscroll-contain px-6 py-4">{children}</div>
        </DialogPanel>
      </div>
    </Dialog>
  );
};
