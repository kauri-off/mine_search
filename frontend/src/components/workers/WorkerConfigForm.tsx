import { useState } from "react";
import { useMutation, useQueryClient } from "@tanstack/react-query";
import { toast } from "sonner";
import { protoToDiscoveryFilterValue, protoToFilterValue, workerApi, type WorkerConfigInput } from "@/api/client";
import type { WorkerInfo } from "@/gen/api_pb";
import { ToggleButton } from "@/components";
import { SegmentedSwitch } from "@/components/SegmentedSwitch";
import { ServerFilterFields } from "@/components/dashboard/ServerFilterFields";
import {
  SEARCH_FILTER_FIELDS,
  UPDATE_FILTER_FIELDS,
  type BoolFilterKey,
  type FilterFieldKey,
  type ServerFilterValue,
} from "@/constants/dashboardFilters";
import { useTranslation } from "@/i18n";

const toForm = (cfg: WorkerInfo["config"]): WorkerConfigInput => ({
  threads: cfg?.threads ?? 0,
  search_module: cfg?.searchModule ?? false,
  update_module: cfg?.updateModule ?? false,
  update_with_connection: cfg?.updateWithConnection ?? false,
  update_interval_secs: cfg?.updateIntervalSecs ?? 600,
  update_concurrency: cfg?.updateConcurrency ?? 50,
  update_filter: protoToFilterValue(cfg?.updateFilter),
  search_filter: protoToDiscoveryFilterValue(cfg?.searchFilter),
});

const toCount = (raw: string) => Math.max(0, Math.trunc(Number(raw)) || 0);

const NumberField = ({ label, value, onChange }: { label: string; value: number; onChange: (v: number) => void }) => (
  <label className="flex items-center justify-between gap-3">
    <span className="text-sm text-slate-400">{label}</span>
    <input
      type="number"
      min={0}
      inputMode="numeric"
      value={value}
      onChange={(e) => onChange(toCount(e.target.value))}
      className="w-24 px-2 py-1 bg-surface border border-border rounded-md text-sm text-slate-200 text-right tabular-nums focus:outline-none focus:ring-1 focus:ring-indigo-500"
    />
  </label>
);

interface FilterBlockProps {
  title: string;
  value: ServerFilterValue;
  fields: FilterFieldKey[];
  onPatch: (patch: Partial<ServerFilterValue>) => void;
}

const FilterBlock = ({ title, value, fields, onPatch }: FilterBlockProps) => (
  <div className="pt-1 space-y-2">
    <div className="text-xs font-medium text-muted">{title}</div>
    <ServerFilterFields
      value={value}
      fields={fields}
      onBoolChange={(key: BoolFilterKey, val) => onPatch({ [key]: val })}
      onJoinStatusChange={(val) => onPatch({ join_status: val })}
      onQueryChange={(val) => onPatch({ query: val || null })}
    />
  </div>
);

export const WorkerConfigForm = ({ worker }: { worker: WorkerInfo }) => {
  const { t } = useTranslation();
  const qc = useQueryClient();
  const live = toForm(worker.config);
  const liveKey = JSON.stringify(live);

  const [form, setForm] = useState(live);
  const [baseline, setBaseline] = useState(liveKey);
  const formKey = JSON.stringify(form);
  if (liveKey !== baseline) {
    setBaseline(liveKey);
    if (formKey === baseline) setForm(live);
  }
  const dirty = formKey !== liveKey;

  const [module, setModule] = useState<"search" | "update">("search");

  const patch = (next: Partial<WorkerConfigInput>) => setForm((p) => ({ ...p, ...next }));

  const mutation = useMutation({
    mutationFn: () => workerApi.updateWorkerConfig(worker.workerId, form),
    onSuccess: () => {
      toast.success(t.workers.accepted);
      qc.invalidateQueries({ queryKey: ["workers"] });
    },
    onError: () => toast.error(t.workers.saveError),
  });

  return (
    <div className="border-t border-border pt-3 space-y-2">
      <div id={`cfg-${worker.workerId}`} className="text-xs font-medium text-slate-400">
        {t.workers.config}
      </div>

      <SegmentedSwitch
        value={module}
        onChange={setModule}
        labelledBy={`cfg-${worker.workerId}`}
        options={[
          { value: "search", label: t.workers.searchTab },
          { value: "update", label: t.workers.updateTab },
        ]}
      />

      {module === "search" ? (
        <div className="space-y-2">
          <ToggleButton label={t.workers.searchModule} active={form.search_module} onClick={() => patch({ search_module: !form.search_module })} />
          <NumberField label={t.workers.threads} value={form.threads} onChange={(threads) => patch({ threads })} />
          <FilterBlock
            title={t.workers.filters}
            value={form.search_filter}
            fields={SEARCH_FILTER_FIELDS}
            onPatch={(p) => setForm((f) => ({ ...f, search_filter: { ...f.search_filter, ...p } }))}
          />
        </div>
      ) : (
        <div className="space-y-2">
          <ToggleButton label={t.workers.updateModule} active={form.update_module} onClick={() => patch({ update_module: !form.update_module })} />
          <ToggleButton label={t.workers.withConnection} active={form.update_with_connection} onClick={() => patch({ update_with_connection: !form.update_with_connection })} />
          <NumberField label={t.workers.updateInterval} value={form.update_interval_secs} onChange={(update_interval_secs) => patch({ update_interval_secs })} />
          <NumberField label={t.workers.updateConcurrency} value={form.update_concurrency} onChange={(update_concurrency) => patch({ update_concurrency })} />
          <FilterBlock
            title={t.workers.filters}
            value={form.update_filter}
            fields={UPDATE_FILTER_FIELDS}
            onPatch={(p) => setForm((f) => ({ ...f, update_filter: { ...f.update_filter, ...p } }))}
          />
        </div>
      )}

      <button
        type="button"
        onClick={() => mutation.mutate()}
        disabled={mutation.isPending || !worker.online || !dirty}
        className="w-full mt-1 py-2 rounded-lg text-sm font-semibold bg-indigo-600 hover:bg-indigo-500 text-white disabled:opacity-50 disabled:cursor-not-allowed"
      >
        {mutation.isPending ? t.workers.saving : t.workers.save}
      </button>
    </div>
  );
};
