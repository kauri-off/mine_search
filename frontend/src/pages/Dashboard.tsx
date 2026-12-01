import { useCallback, useEffectEvent, useLayoutEffect, useMemo, useState } from "react";
import { Navigate, useLocation, useNavigationType, useSearchParams } from "react-router-dom";
import { keepPreviousData, useInfiniteQuery } from "@tanstack/react-query";
import { toast } from "sonner";
import { LayoutGrid, Link2, Plus, Rows3, SlidersHorizontal, Upload, X } from "lucide-react";
import { serverApi } from "@/api/client";
import { areFiltersDefault, type BoolFilterKey, type Filters } from "@/constants/dashboardFilters";
import { clearFilters, loadFilters, saveFilters } from "@/utils/filterStorage";
import { filtersToParams, hasFilterParams, paramsToFilters } from "@/utils/filterParams";
import { copyText } from "@/utils/clipboard";
import { FilterSidebar } from "@/components/dashboard/FilterSidebar";
import { AddTargetForm } from "@/components/dashboard/AddTargetForm";
import { BulkImportModal } from "@/components/dashboard/BulkImportModal";
import { ServerGrid } from "@/components/dashboard/ServerGrid";
import { Drawer } from "@/components/Drawer";
import { useDensity } from "@/hooks/useDensity";
import { useTranslation } from "@/i18n";
import { cn } from "@/cn";
import type { JoinStatus } from "@/types";

const toolbarButton =
  "flex items-center gap-2 px-3 py-2 rounded-lg text-sm font-medium bg-surface border border-border text-slate-400 hover:text-slate-200 hover:border-border-hover";

const DashboardView = () => {
  const { t } = useTranslation();
  const [params, setParams] = useSearchParams();
  const filters = useMemo(() => paramsToFilters(params), [params]);
  const [density, setDensity] = useDensity();
  const [showAddTarget, setShowAddTarget] = useState(false);
  const [showBulkImport, setShowBulkImport] = useState(false);
  const [showMobileFilters, setShowMobileFilters] = useState(false);

  const { key } = useLocation();
  const navigationType = useNavigationType();
  const [queryDraft, setQueryDraft] = useState<string | null>(null);
  const [syncedLocation, setSyncedLocation] = useState({ key, query: filters.query });
  if (key !== syncedLocation.key) {
    setSyncedLocation({ key, query: filters.query });
    if (navigationType !== "REPLACE" || filters.query !== syncedLocation.query) {
      setQueryDraft(null);
    }
  }

  const patchFilters = (patch: Partial<Filters>) => {
    const next = { ...paramsToFilters(new URLSearchParams(window.location.search)), ...patch };
    saveFilters(next);
    setParams(filtersToParams(next), { replace: true });
  };

  const commitQuery = useEffectEvent((value: string) => {
    const query = value.trim() || null;
    if (query === filters.query) setQueryDraft(null);
    patchFilters({ query });
  });

  useLayoutEffect(() => {
    if (queryDraft === null) return;
    const timer = setTimeout(() => commitQuery(queryDraft), 400);
    const cancel = () => clearTimeout(timer);
    window.addEventListener("popstate", cancel);
    return () => {
      window.removeEventListener("popstate", cancel);
      cancel();
    };
  }, [queryDraft]);

  const resetFilters = () => {
    clearFilters();
    setQueryDraft(null);
    setParams(new URLSearchParams(), { replace: true });
  };

  const {
    data,
    fetchNextPage,
    hasNextPage,
    isFetching,
    isFetchingNextPage,
    isFetchNextPageError,
    isLoading,
    isError,
    isPlaceholderData,
    refetch,
  } = useInfiniteQuery({
    queryKey: ["servers", filters],
    queryFn: ({ pageParam }) => serverApi.fetchServerList({ ...filters, offset_id: pageParam }),
    getNextPageParam: (lastPage) =>
      lastPage.length < filters.limit ? undefined : lastPage.at(-1)!.id,
    initialPageParam: null as number | null,
    placeholderData: keepPreviousData,
  });

  const onEndReached = useCallback(() => {
    if (hasNextPage && !isFetching) fetchNextPage({ cancelRefetch: false });
  }, [hasNextPage, isFetching, fetchNextPage]);

  const allServers = useMemo(() => data?.pages.flat() ?? [], [data]);
  const filtersActive = !areFiltersDefault(filters);

  const copyLink = async () => {
    if (await copyText(window.location.href)) toast.success(t.toolbar.linkCopied);
    else toast.error(t.common.copyFailed);
  };

  const sidebarProps = {
    filters: { ...filters, query: queryDraft ?? filters.query },
    filtersActive,
    onBoolChange: (field: BoolFilterKey, value: boolean | null) => patchFilters({ [field]: value }),
    onJoinStatusChange: (value: JoinStatus | null) => patchFilters({ join_status: value }),
    onQueryChange: setQueryDraft,
    onReset: resetFilters,
  };

  const densityOptions = [
    { value: "comfortable" as const, label: t.toolbar.comfortable, Icon: LayoutGrid },
    { value: "compact" as const, label: t.toolbar.compact, Icon: Rows3 },
  ];

  return (
    <div className="flex flex-1 overflow-hidden">
      <div className="hidden md:flex">
        <FilterSidebar {...sidebarProps} />
      </div>

      <Drawer isOpen={showMobileFilters} onClose={() => setShowMobileFilters(false)} label={t.filters.label}>
        <FilterSidebar {...sidebarProps} onClose={() => setShowMobileFilters(false)} />
      </Drawer>

      <div className="flex-1 flex flex-col overflow-hidden min-w-0">
        <div className="px-3 pt-3 sm:px-6 sm:pt-5 shrink-0">
          <div className="flex items-center justify-between gap-2 mb-5">
            <div className="flex items-center gap-2 min-w-0">
              <div className="md:hidden flex items-center">
                <button
                  type="button"
                  onClick={() => setShowMobileFilters(true)}
                  className={cn(
                    "flex items-center gap-1.5 px-3 py-2 rounded-lg text-sm font-medium border",
                    filtersActive
                      ? "bg-indigo-950/30 border-indigo-600/50 text-indigo-300"
                      : "bg-surface border-border text-slate-400",
                  )}
                >
                  <SlidersHorizontal className="w-3.5 h-3.5" />
                  {t.filters.label}
                </button>
                {filtersActive && (
                  <button type="button" onClick={resetFilters} aria-label={t.filters.reset} className="p-2 text-slate-400 hover:text-slate-200">
                    <X className="w-3.5 h-3.5" />
                  </button>
                )}
              </div>
              {allServers.length > 0 && (
                <p className="text-sm text-muted whitespace-nowrap">
                  {t.dashboard.loaded}:{" "}
                  <span className="text-slate-300 font-medium tabular-nums">{allServers.length.toLocaleString()}</span>
                </p>
              )}
            </div>
            <div className="flex items-center gap-2 shrink-0">
              <div role="group" aria-label={t.toolbar.density} className="hidden sm:flex rounded-lg border border-border bg-surface p-0.5">
                {densityOptions.map(({ value, label, Icon }) => (
                  <button
                    key={value}
                    type="button"
                    aria-pressed={density === value}
                    aria-label={label}
                    title={label}
                    onClick={() => setDensity(value)}
                    className={cn(
                      "p-1.5 rounded-md",
                      density === value ? "bg-border text-slate-200" : "text-faint hover:text-slate-300",
                    )}
                  >
                    <Icon className="w-3.5 h-3.5" />
                  </button>
                ))}
              </div>
              {filtersActive && (
                <button type="button" onClick={copyLink} aria-label={t.toolbar.copyLink} title={t.toolbar.copyLink} className={toolbarButton}>
                  <Link2 className="w-3.5 h-3.5" />
                </button>
              )}
              <button type="button" onClick={() => setShowBulkImport(true)} aria-label={t.dashboard.bulkImport} className={toolbarButton}>
                <Upload className="w-3.5 h-3.5" />
                <span className="hidden sm:inline">{t.dashboard.bulkImport}</span>
              </button>
              <button
                type="button"
                onClick={() => setShowAddTarget(true)}
                aria-label={t.dashboard.addTarget}
                className="flex items-center gap-2 px-3 py-2 rounded-lg text-sm font-medium bg-indigo-600 hover:bg-indigo-500 text-white"
              >
                <Plus className="w-3.5 h-3.5" />
                <span className="hidden sm:inline">{t.dashboard.addTarget}</span>
              </button>
            </div>
          </div>
        </div>

        <ServerGrid
          key={params.toString()}
          scrollKey={params.toString()}
          density={density}
          servers={allServers}
          isEmpty={data?.pages[0]?.length === 0}
          isLoading={isLoading}
          isError={isError && !isFetchNextPageError}
          isLoadMoreError={isFetchNextPageError}
          isStale={isPlaceholderData}
          filtersActive={filtersActive}
          onRetry={refetch}
          onRetryLoadMore={fetchNextPage}
          onClearFilters={resetFilters}
          isFetchingNextPage={isFetchingNextPage}
          hasNextPage={!!hasNextPage}
          onEndReached={onEndReached}
        />
      </div>

      <AddTargetForm isOpen={showAddTarget} onClose={() => setShowAddTarget(false)} />
      <BulkImportModal isOpen={showBulkImport} onClose={() => setShowBulkImport(false)} />
    </div>
  );
};

export const Dashboard = () => {
  const [params] = useSearchParams();
  if (!hasFilterParams(params)) {
    const stored = loadFilters();
    if (!areFiltersDefault(stored)) {
      return <Navigate replace to={{ search: filtersToParams(stored).toString() }} />;
    }
  }
  return <DashboardView />;
};
