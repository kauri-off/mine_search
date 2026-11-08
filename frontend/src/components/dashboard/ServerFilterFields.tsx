import { useId } from "react";
import { useTranslation } from "@/i18n";
import type { JoinStatus } from "@/types";
import { JOIN_STATUSES } from "@/constants/serverDetail";
import type { BoolFilterKey, FilterFieldKey, ServerFilterValue } from "@/constants/dashboardFilters";
import { TriStateSelect } from "./TriStateSelect";

interface ServerFilterFieldsProps {
  value: ServerFilterValue;
  fields: FilterFieldKey[];
  onBoolChange: (key: BoolFilterKey, value: boolean | null) => void;
  onJoinStatusChange: (value: JoinStatus | null) => void;
  onQueryChange: (value: string) => void;
}

const inputBase =
  "w-full bg-surface border border-border rounded-lg text-sm text-slate-200 focus:outline-none focus:ring-1 focus:ring-indigo-500 focus:border-indigo-500 transition-colors";

export const ServerFilterFields = ({
  value,
  fields,
  onBoolChange,
  onJoinStatusChange,
  onQueryChange,
}: ServerFilterFieldsProps) => {
  const { t } = useTranslation();
  const id = useId();

  return (
    <>
      {fields.map((key) => {
        if (key === "query") {
          return (
            <input
              key={key}
              type="search"
              aria-label={t.toolbar.search}
              value={value.query ?? ""}
              onChange={(e) => onQueryChange(e.target.value)}
              placeholder={t.dashboard.searchPlaceholder}
              className={`${inputBase} px-3 py-2 placeholder-faint`}
            />
          );
        }

        if (key === "join_status") {
          const selectId = `${id}-join`;
          return (
            <div key={key} className="flex flex-col gap-1">
              <label htmlFor={selectId} className="text-xs text-slate-400">
                {t.joinStatus.label}
              </label>
              <select
                id={selectId}
                value={value.join_status ?? ""}
                onChange={(e) => onJoinStatusChange((e.target.value || null) as JoinStatus | null)}
                className={`${inputBase} px-2 py-1.5`}
              >
                <option value="">{t.filters.triState.all}</option>
                {JOIN_STATUSES.map((status) => (
                  <option key={status} value={status}>
                    {t.joinStatus.values[status]}
                  </option>
                ))}
              </select>
            </div>
          );
        }

        const boolKey = key as BoolFilterKey;
        const labelId = `${id}-${boolKey}`;
        return (
          <div key={key} className="flex flex-col gap-1">
            <span id={labelId} className="text-xs text-slate-400">
              {t.filters.fields[boolKey]}
            </span>
            <TriStateSelect
              value={value[boolKey]}
              onChange={(next) => onBoolChange(boolKey, next)}
              labelAll={t.filters.triState.all}
              labelYes={t.filters.triState.yes}
              labelNo={t.filters.triState.no}
              labelledBy={labelId}
            />
          </div>
        );
      })}
    </>
  );
};
