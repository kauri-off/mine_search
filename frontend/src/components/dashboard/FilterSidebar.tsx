import { useTranslation } from "@/i18n";
import type { BoolFilterKey, FilterFieldKey, Filters } from "@/constants/dashboardFilters";
import type { JoinStatus } from "@/types";
import { X } from "lucide-react";
import { ServerFilterFields } from "./ServerFilterFields";

const SIDEBAR_FIELDS: FilterFieldKey[] = [
  "online",
  "licensed",
  "checked",
  "crashed",
  "requires_mods",
  "has_players",
  "has_none_players",
  "join_status",
];

interface FilterSidebarProps {
  filters: Filters;
  canReset: boolean;
  persistenceWarning?: string;
  onBoolChange: (key: BoolFilterKey, value: boolean | null) => void;
  onJoinStatusChange: (value: JoinStatus | null) => void;
  onQueryChange: (value: string) => void;
  onReset: () => void;
  onClose?: () => void;
}

export const FilterSidebar = ({
  filters,
  canReset,
  persistenceWarning,
  onBoolChange,
  onJoinStatusChange,
  onQueryChange,
  onReset,
  onClose,
}: FilterSidebarProps) => {
  const { t } = useTranslation();

  return (
    <aside aria-label={t.filters.label} className="w-52 shrink-0 bg-panel border-r border-border flex flex-col overflow-y-auto overscroll-contain h-full">
      <div className="px-4 py-4 border-b border-border">
        <div className="flex items-center justify-between mb-3">
          <p className="text-xs font-semibold text-slate-400 uppercase tracking-wider">{t.filters.label}</p>
          {onClose && (
            <button type="button" onClick={onClose} aria-label={t.common.close} className="p-1 text-faint hover:text-slate-300">
              <X className="w-4 h-4" />
            </button>
          )}
        </div>
        <input
          type="search"
          data-global-search
          aria-label={t.toolbar.search}
          enterKeyHint="search"
          value={filters.query ?? ""}
          onChange={(e) => onQueryChange(e.target.value)}
          placeholder={t.dashboard.searchPlaceholder}
          className="w-full bg-surface border border-border rounded-lg px-3 py-2 text-sm text-slate-200 placeholder-faint focus:outline-none focus:ring-1 focus:ring-indigo-500 focus:border-indigo-500 transition-colors"
        />
        {persistenceWarning && <p role="alert" className="mt-2 text-xs text-amber-400">{persistenceWarning}</p>}
      </div>

      <div className="flex-1 px-4 py-3 space-y-3">
        <ServerFilterFields
          value={filters}
          fields={SIDEBAR_FIELDS}
          onBoolChange={onBoolChange}
          onJoinStatusChange={onJoinStatusChange}
          onQueryChange={onQueryChange}
        />
      </div>

      {canReset && (
        <div className="px-4 py-3 border-t border-border">
          <button type="button" onClick={onReset} className="w-full text-xs text-slate-400 hover:text-red-400 py-1">
            {t.filters.reset}
          </button>
        </div>
      )}
    </aside>
  );
};
