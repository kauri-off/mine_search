import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { keepPreviousData, useInfiniteQuery } from "@tanstack/react-query";
import { useVirtualizer } from "@tanstack/react-virtual";
import { Link, useSearchParams } from "react-router-dom";
import { Search, ExternalLink, X } from "lucide-react";
import type { PlayerSearchResponse, PlayerStatus } from "@/types";
import { serverApi } from "@/api/client";
import { useTranslation } from "@/i18n";
import { CopyButton, ErrorState, Spinner, StatusBlock } from "@/components";
import { PLAYER_STATUSES, PLAYER_STATUS_COLOR } from "@/constants/serverDetail";
import { cn } from "@/cn";
import { formatAddress, serverPath } from "@/utils/address";
import { boolParam, parseBool } from "@/utils/filterParams";
import { absoluteTime, relativeTime } from "@/utils/time";

const LIMIT = 50;
const ROW_GRID = "sm:grid-cols-[minmax(0,2fr)_minmax(0,1fr)_10rem]";

const filterBtnClass = (active: boolean) =>
  cn(
    "px-3 py-1.5 rounded-lg text-sm font-medium border",
    active
      ? "bg-indigo-600/20 border-indigo-600/30 text-indigo-300"
      : "bg-surface border-border text-slate-400 hover:text-slate-200 hover:border-border-hover",
  );

interface PlayerRowsProps {
  players: PlayerSearchResponse[];
  isStale: boolean;
  hasNextPage: boolean;
  isFetchingNextPage: boolean;
  isLoadMoreError: boolean;
  onRetryLoadMore: () => void;
  onEndReached: () => void;
}

const PlayerRows = ({
  players,
  isStale,
  hasNextPage,
  isFetchingNextPage,
  isLoadMoreError,
  onRetryLoadMore,
  onEndReached,
}: PlayerRowsProps) => {
  const { t } = useTranslation();
  const scrollRef = useRef<HTMLDivElement>(null);

  // See docs/adr/0005-browser-deployment-and-protocol-adapter.md#adapt-generated-types-at-the-browser-api-boundary
  // eslint-disable-next-line react-hooks/incompatible-library
  const virtualizer = useVirtualizer({
    count: players.length,
    getScrollElement: () => scrollRef.current,
    estimateSize: () => 45,
    overscan: 12,
  });
  const virtualRows = virtualizer.getVirtualItems();
  const lastIndex = virtualRows.at(-1)?.index ?? -1;

  useEffect(() => {
    if (lastIndex >= players.length - 1 && hasNextPage && !isFetchingNextPage && !isLoadMoreError) {
      onEndReached();
    }
  }, [lastIndex, players.length, hasNextPage, isFetchingNextPage, isLoadMoreError, onEndReached]);

  return (
    <div
      role="table"
      aria-label={t.players.title}
      aria-rowcount={hasNextPage ? -1 : players.length + 1}
      className={cn(
        "bg-panel border border-border rounded-xl overflow-hidden flex flex-col flex-1 min-h-0 transition-opacity duration-150",
        isStale && "opacity-60",
      )}
    >
      <div role="row" aria-rowindex={1} className={cn("hidden sm:grid border-b border-border text-muted text-xs font-medium shrink-0", ROW_GRID)}>
        <div role="columnheader" className="pb-2.5 pt-3 pl-5">{t.players.name}</div>
        <div role="columnheader" className="pb-2.5 pt-3 px-3">{t.players.server}</div>
        <div role="columnheader" className="pb-2.5 pt-3 pr-5 text-right">{t.players.lastSeen}</div>
      </div>

      <div ref={scrollRef} className="overflow-y-auto overscroll-contain flex-1">
        <div role="rowgroup" style={{ height: virtualizer.getTotalSize(), position: "relative", width: "100%" }}>
          {virtualRows.map((vr) => {
            const player = players[vr.index];
            return (
              <div
                key={player.id}
                data-index={vr.index}
                ref={virtualizer.measureElement}
                role="row"
                aria-rowindex={vr.index + 2}
                className={cn(
                  "group flex flex-wrap items-center gap-y-1 py-3 px-4 sm:py-0 sm:px-0 sm:grid sm:items-center border-b border-surface hover:bg-white/[0.02] transition-colors duration-150 absolute top-0 left-0 w-full",
                  ROW_GRID,
                )}
                style={{ transform: `translateY(${vr.start}px)` }}
              >
                <div role="cell" className="w-full sm:w-auto sm:py-2.5 sm:pl-5 sm:pr-3 min-w-0">
                  <div className="flex items-center gap-2 min-w-0">
                    <img
                      src={`https://mc-heads.net/avatar/${encodeURIComponent(player.name)}/28`}
                      alt=""
                      loading="lazy"
                      referrerPolicy="no-referrer"
                      width={28}
                      height={28}
                      className="w-7 h-7 rounded bg-surface shrink-0"
                    />
                    <StatusBlock label={t.playerStatus.values[player.status]} active activeColor={PLAYER_STATUS_COLOR[player.status]} />
                    <span className="text-slate-200 font-medium truncate" title={player.name}>
                      {player.name}
                    </span>
                    <span
                      className={cn(
                        "px-1.5 py-0.5 rounded text-[10px] font-medium border shrink-0",
                        player.licensed
                          ? "bg-green-500/15 text-green-300 border-green-500/30"
                          : "bg-red-500/15 text-red-300 border-red-500/30",
                      )}
                    >
                      {player.licensed ? t.players.licensed : t.players.cracked}
                    </span>
                    <span className="flex items-center gap-1 shrink-0 pointer-fine:opacity-0 pointer-fine:group-hover:opacity-100 pointer-fine:focus-within:opacity-100 transition-opacity duration-150">
                      <CopyButton text={player.name} label={t.players.copyName} />
                      <a
                        href={`https://namemc.com/profile/${encodeURIComponent(player.name)}`}
                        target="_blank"
                        rel="noopener noreferrer"
                        className="press inline-flex items-center justify-center w-6 h-6 rounded-md bg-surface hover:bg-border text-faint hover:text-indigo-400"
                        title={t.players.viewOnNamemc}
                        aria-label={t.players.viewOnNamemc}
                      >
                        <ExternalLink className="w-3 h-3" />
                      </a>
                    </span>
                  </div>
                </div>
                <div role="cell" className="flex-1 min-w-0 sm:py-2.5 sm:px-3">
                  <Link to={serverPath(player.server_id)} className="text-indigo-400 hover:text-indigo-300 hover:underline text-xs truncate block">
                    {formatAddress(player.server_ip, player.server_port)}
                  </Link>
                </div>
                <div role="cell" className="ml-auto sm:ml-0 sm:py-2.5 sm:pr-5 text-right shrink-0">
                  <span className="text-xs text-muted" title={absoluteTime(player.last_seen_at, t.dateFnsLocale)}>
                    {relativeTime(player.last_seen_at, t.dateFnsLocale)}
                  </span>
                </div>
              </div>
            );
          })}
        </div>

        {isFetchingNextPage && (
          <div className="flex justify-center py-4">
            <Spinner className="w-5 h-5" />
          </div>
        )}
        {isLoadMoreError && !isFetchingNextPage && (
          <ErrorState compact message={t.toolbar.loadMoreError} onRetry={onRetryLoadMore} />
        )}
        {!hasNextPage && players.length > 0 && <p className="text-xs text-faint text-center py-3">{t.players.end}</p>}
      </div>
    </div>
  );
};

export const Players = () => {
  const { t } = useTranslation();
  const [params, setParams] = useSearchParams();

  const urlName = params.get("q") ?? "";
  const rawStatus = params.get("status") as PlayerStatus | null;
  const statusFilter = rawStatus && PLAYER_STATUSES.includes(rawStatus) ? rawStatus : null;
  const licenseFilter = parseBool(params.get("licensed"));

  const [nameInput, setNameInput] = useState(urlName);
  const [syncedName, setSyncedName] = useState(urlName);
  if (urlName !== syncedName) {
    setSyncedName(urlName);
    setNameInput(urlName);
  }

  const timer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const cancelTimer = () => {
    if (timer.current) clearTimeout(timer.current);
    timer.current = null;
  };
  useEffect(() => cancelTimer, []);

  const patchParams = (patch: Record<string, string | null>) => {
    const next = new URLSearchParams(window.location.search);
    for (const [key, value] of Object.entries(patch)) {
      if (value === null || value === "") next.delete(key);
      else next.set(key, value);
    }
    setParams(next, { replace: true });
  };

  const handleNameChange = (value: string) => {
    setNameInput(value);
    cancelTimer();
    timer.current = setTimeout(() => patchParams({ q: value.trim() }), 400);
  };

  const setStatus = (status: PlayerStatus | null) => patchParams({ status });
  const setLicense = (value: boolean | null) => patchParams({ licensed: value === null ? null : boolParam(value) });

  const hasActiveFilters = statusFilter !== null || licenseFilter !== null || urlName !== "";

  const clearAllFilters = () => {
    cancelTimer();
    setNameInput("");
    setParams(new URLSearchParams(), { replace: true });
  };

  const {
    data,
    fetchNextPage,
    hasNextPage,
    isFetchingNextPage,
    isFetchNextPageError,
    isLoading,
    isError,
    isPlaceholderData,
    refetch,
  } = useInfiniteQuery({
    queryKey: ["players", urlName, statusFilter, licenseFilter],
    queryFn: ({ pageParam }) =>
      serverApi.searchPlayers({
        limit: LIMIT,
        offset_id: pageParam,
        name_contains: urlName || null,
        status: statusFilter,
        licensed: licenseFilter,
      }),
    getNextPageParam: (lastPage) => (lastPage.length < LIMIT ? undefined : lastPage.at(-1)!.id),
    initialPageParam: null as number | null,
    placeholderData: keepPreviousData,
  });

  const onEndReached = useCallback(() => {
    if (hasNextPage) fetchNextPage();
  }, [hasNextPage, fetchNextPage]);

  const allPlayers = useMemo(() => data?.pages.flat() ?? [], [data]);
  const isEmpty = !isLoading && !isError && allPlayers.length === 0;
  const fatalError = isError && !isFetchNextPageError;

  return (
    <div className="flex-1 flex flex-col overflow-hidden">
      <div className="px-3 pt-3 sm:px-6 sm:pt-5 max-w-screen-xl mx-auto w-full shrink-0">
        <h1 className="text-xl font-bold text-slate-100 mb-5">{t.players.title}</h1>

        <div className="flex flex-col gap-3 mb-5">
          <div className="relative max-w-sm">
            <Search className="absolute left-3 top-1/2 -translate-y-1/2 w-4 h-4 text-faint pointer-events-none" aria-hidden="true" />
            <input
              type="search"
              data-global-search
              aria-label={t.players.searchPlaceholder}
              enterKeyHint="search"
              value={nameInput}
              onChange={(e) => handleNameChange(e.target.value)}
              placeholder={t.players.searchPlaceholder}
              className="w-full pl-9 pr-3 py-2 rounded-lg bg-surface border border-border text-sm text-slate-200 placeholder-faint focus:outline-none focus:ring-1 focus:ring-indigo-500 focus:border-indigo-500 transition-colors"
            />
          </div>

          <div className="flex flex-wrap gap-4">
            <div role="group" aria-label={t.playerStatus.label} className="flex items-center gap-1.5 flex-wrap">
              <button type="button" aria-pressed={statusFilter === null} onClick={() => setStatus(null)} className={filterBtnClass(statusFilter === null)}>
                {t.players.statusAll}
              </button>
              {PLAYER_STATUSES.map((s) => (
                <button
                  key={s}
                  type="button"
                  aria-pressed={statusFilter === s}
                  onClick={() => setStatus(statusFilter === s ? null : s)}
                  className={filterBtnClass(statusFilter === s)}
                >
                  {t.playerStatus.values[s]}
                </button>
              ))}
            </div>

            <div role="group" aria-label={t.players.license} className="flex items-center gap-1.5 flex-wrap">
              <button type="button" aria-pressed={licenseFilter === null} onClick={() => setLicense(null)} className={filterBtnClass(licenseFilter === null)}>
                {t.players.licenseAll}
              </button>
              <button type="button" aria-pressed={licenseFilter === true} onClick={() => setLicense(licenseFilter === true ? null : true)} className={filterBtnClass(licenseFilter === true)}>
                {t.players.licensed}
              </button>
              <button type="button" aria-pressed={licenseFilter === false} onClick={() => setLicense(licenseFilter === false ? null : false)} className={filterBtnClass(licenseFilter === false)}>
                {t.players.cracked}
              </button>
            </div>

            {hasActiveFilters && (
              <button type="button" onClick={clearAllFilters} className="flex items-center gap-1 px-3 py-1.5 rounded-lg text-sm font-medium text-slate-400 hover:text-slate-200">
                <X className="w-3.5 h-3.5" />
                {t.players.clearFilters}
              </button>
            )}
          </div>
        </div>

        {allPlayers.length > 0 && (
          <p className="text-sm text-muted mb-3">
            {t.players.loaded}: <span className="text-slate-300 font-medium tabular-nums">{allPlayers.length.toLocaleString()}</span>
          </p>
        )}
      </div>

      <div className="flex-1 min-h-0 px-3 sm:px-6 pb-3 max-w-screen-xl mx-auto w-full flex flex-col">
        {isLoading ? (
          <div className="flex justify-center py-16">
            <Spinner className="w-8 h-8" />
          </div>
        ) : fatalError ? (
          <ErrorState message={t.players.error} onRetry={() => refetch()} />
        ) : isEmpty ? (
          <div className="flex flex-col items-center gap-3 py-10 text-center">
            <p className="text-sm text-muted">{hasActiveFilters ? t.players.emptyFiltered : t.players.empty}</p>
            {hasActiveFilters && (
              <button type="button" onClick={clearAllFilters} className="flex items-center gap-1 px-4 py-2 rounded-lg text-sm font-medium bg-surface border border-border text-slate-300 hover:border-border-hover">
                <X className="w-3.5 h-3.5" />
                {t.players.clearFilters}
              </button>
            )}
          </div>
        ) : (
          <PlayerRows
            key={params.toString()}
            players={allPlayers}
            isStale={isPlaceholderData}
            hasNextPage={!!hasNextPage}
            isFetchingNextPage={isFetchingNextPage}
            isLoadMoreError={isFetchNextPageError}
            onRetryLoadMore={fetchNextPage}
            onEndReached={onEndReached}
          />
        )}
      </div>
    </div>
  );
};
