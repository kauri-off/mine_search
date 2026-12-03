import { useMemo, useState } from "react";
import { useNavigate } from "react-router-dom";
import { Dialog, DialogPanel, Combobox, ComboboxInput, ComboboxOption, ComboboxOptions } from "@headlessui/react";
import { keepPreviousData, useQuery } from "@tanstack/react-query";
import { BarChart3, Cpu, FlaskConical, Keyboard, LayoutDashboard, Search, Server, Users, type LucideIcon } from "lucide-react";
import { serverApi } from "@/api/client";
import { DEFAULT_FILTERS } from "@/constants/dashboardFilters";
import { useDebouncedValue } from "@/hooks/useDebouncedValue";
import { useTranslation } from "@/i18n";
import { cn } from "@/cn";
import { formatAddress, serverPath } from "@/utils/address";

interface CommandItem {
  id: string;
  label: string;
  hint?: string;
  icon: LucideIcon;
  mono?: boolean;
  run: () => void;
}

interface CommandPaletteProps {
  onClose: () => void;
  onShowHelp: () => void;
}

const Group = ({ title, items }: { title: string; items: CommandItem[] }) =>
  items.length === 0 ? null : (
    <div className="py-1">
      <p className="px-3 py-1 text-[11px] font-medium uppercase tracking-wider text-faint">{title}</p>
      {items.map((item) => (
        <ComboboxOption
          key={item.id}
          value={item}
          className="flex items-center gap-2.5 px-3 py-2 mx-1 rounded-lg text-sm text-slate-300 cursor-pointer data-focus:bg-indigo-600/20 data-focus:text-indigo-200"
        >
          <item.icon className="w-4 h-4 shrink-0" aria-hidden="true" />
          <span className={cn("truncate", item.mono && "font-mono text-[13px]")}>{item.label}</span>
          {item.hint && <span className="ml-auto text-xs text-faint truncate">{item.hint}</span>}
        </ComboboxOption>
      ))}
    </div>
  );

export const CommandPalette = ({ onClose, onShowHelp }: CommandPaletteProps) => {
  const { t } = useTranslation();
  const navigate = useNavigate();
  const [query, setQuery] = useState("");
  const trimmed = query.trim();
  const debounced = useDebouncedValue(trimmed, 200);

  const { data: servers, isFetching } = useQuery({
    queryKey: ["palette", debounced],
    queryFn: async () =>
      (await serverApi.fetchServerList({ ...DEFAULT_FILTERS, limit: 8, query: debounced })).servers,
    enabled: debounced.length >= 2,
    placeholderData: keepPreviousData,
    staleTime: 30_000,
  });

  const go = (to: string) => {
    onClose();
    navigate(to);
  };

  const pages = useMemo<CommandItem[]>(() => {
    const entries: [string, string, LucideIcon][] = [
      ["/", t.dashboard.title, LayoutDashboard],
      ["/stats", t.stats.title, BarChart3],
      ["/players", t.players.title, Users],
      ["/workers", t.workers.title, Cpu],
      ["/advanced", t.advanced.title, FlaskConical],
    ];
    const needle = trimmed.toLowerCase();
    return entries
      .filter(([, label]) => label.toLowerCase().includes(needle))
      .map(([to, label, icon]) => ({ id: to, label, icon, run: () => go(to) }));
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [t, trimmed]);

  const serverItems: CommandItem[] =
    trimmed.length >= 2
      ? (servers ?? []).map((s) => ({
          id: `server-${s.id}`,
          label: formatAddress(s.ip, s.port),
          hint: s.version_name,
          icon: Server,
          mono: true,
          run: () => go(serverPath(s.id)),
        }))
      : [];

  const actions: CommandItem[] = [];
  if (trimmed) {
    actions.push({
      id: "filter",
      label: t.palette.searchDashboard(trimmed),
      icon: Search,
      run: () => go(`/?q=${encodeURIComponent(trimmed)}`),
    });
  } else {
    actions.push({
      id: "help",
      label: t.shortcuts.title,
      icon: Keyboard,
      run: () => {
        onClose();
        onShowHelp();
      },
    });
  }

  return (
    <Dialog open onClose={onClose} aria-label={t.palette.open} className="relative z-50">
      <div className="fixed inset-0 bg-black/60" aria-hidden="true" />
      <div className="fixed inset-0 flex items-start justify-center px-4 pt-[12dvh]">
        <DialogPanel className="w-full max-w-lg bg-panel border border-border rounded-2xl shadow-2xl shadow-black/60 overflow-hidden">
          <Combobox<CommandItem | null> value={null} onChange={(item) => item?.run()}>
            <div className="flex items-center gap-2.5 px-4 border-b border-border">
              <Search className="w-4 h-4 text-faint shrink-0" aria-hidden="true" />
              <ComboboxInput
                autoFocus
                aria-label={t.palette.placeholder}
                placeholder={t.palette.placeholder}
                onChange={(e) => setQuery(e.target.value)}
                className="w-full bg-transparent py-3.5 text-sm text-slate-100 placeholder-faint focus:outline-none"
              />
            </div>
            <ComboboxOptions static className="max-h-[50dvh] overflow-y-auto overscroll-contain py-1 focus:outline-none">
              <Group title={t.palette.pages} items={pages} />
              <Group title={t.palette.servers} items={serverItems} />
              <Group title={t.palette.actions} items={actions} />
              {isFetching && trimmed.length >= 2 && serverItems.length === 0 && (
                <p className="px-4 py-2 text-xs text-faint">{t.palette.searching}</p>
              )}
            </ComboboxOptions>
          </Combobox>
        </DialogPanel>
      </div>
    </Dialog>
  );
};
