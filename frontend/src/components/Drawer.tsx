import { Dialog, DialogBackdrop, DialogPanel } from "@headlessui/react";

interface DrawerProps {
  isOpen: boolean;
  onClose: () => void;
  label: string;
  children: React.ReactNode;
}

export const Drawer = ({ isOpen, onClose, label, children }: DrawerProps) => (
  <Dialog open={isOpen} onClose={onClose} aria-label={label} className="relative z-50 md:hidden">
    <DialogBackdrop transition className="overlay-fade fixed inset-0 bg-black/60" />
    <DialogPanel transition className="drawer-panel fixed inset-y-0 left-0 flex max-w-[85vw]">
      {children}
    </DialogPanel>
  </Dialog>
);
