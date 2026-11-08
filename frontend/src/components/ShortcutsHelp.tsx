import type { ReactNode } from "react";
import { Modal } from "./Modal";
import { Kbd } from "@/components";
import { useTranslation } from "@/i18n";

export const ShortcutsHelp = ({ isOpen, onClose }: { isOpen: boolean; onClose: () => void }) => {
  const { t } = useTranslation();
  const s = t.shortcuts;
  const go = (key: string): ReactNode => (
    <>
      <Kbd>g</Kbd> <span className="text-xs text-faint">{s.then}</span> <Kbd>{key}</Kbd>
    </>
  );
  const rows: [string, ReactNode][] = [
    [s.palette, <><Kbd>Ctrl</Kbd> <Kbd>K</Kbd></>],
    [s.focusSearch, <Kbd>/</Kbd>],
    [s.help, <Kbd>?</Kbd>],
    [s.goDashboard, go("d")],
    [s.goStats, go("s")],
    [s.goPlayers, go("p")],
    [s.goWorkers, go("w")],
  ];

  return (
    <Modal isOpen={isOpen} onClose={onClose} title={s.title}>
      <dl className="space-y-2.5">
        {rows.map(([label, keys]) => (
          <div key={label} className="flex items-center justify-between gap-4 text-sm">
            <dt className="text-slate-300">{label}</dt>
            <dd className="flex items-center gap-1 shrink-0">{keys}</dd>
          </div>
        ))}
      </dl>
    </Modal>
  );
};
