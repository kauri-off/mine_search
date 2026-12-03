import { useEffect, useRef } from "react";
import { useVirtualizer } from "@tanstack/react-virtual";
import { SearchX } from "lucide-react";
import type { ServerInfoResponse } from "@/types";
import { useTranslation } from "@/i18n";
import { ErrorState, Spinner } from "@/components";
import { useAdvancedMembership } from "@/hooks/useAdvancedQueue";
import { useColumns } from "@/hooks/useColumns";
import type { Density } from "@/hooks/useDensity";
import { cn } from "@/cn";
import { ServerCard, SkeletonCard } from "./ServerCard";

interface ServerGridProps {
  servers: ServerInfoResponse[];
  scrollKey: string;
  density: Density;
  isEmpty: boolean;
  isLoading: boolean;
  isError: boolean;
  isLoadMoreError: boolean;
  isStale: boolean;
  filtersActive: boolean;
  onRetry: () => void;
  onRetryLoadMore: () => void;
  onClearFilters: () => void;
  isFetchingNextPage: boolean;
  hasNextPage: boolean;
  onEndReached: () => void;
}

const savedScroll = { key: "", offset: 0 };

type VirtualGridProps = Pick<
  ServerGridProps,
  | "servers"
  | "scrollKey"
  | "density"
  | "isStale"
  | "isLoadMoreError"
  | "onRetryLoadMore"
  | "isFetchingNextPage"
  | "hasNextPage"
  | "onEndReached"
>;

const VirtualGrid = ({
  servers,
  scrollKey,
  density,
  isStale,
  isLoadMoreError,
  onRetryLoadMore,
  isFetchingNextPage,
  hasNextPage,
  onEndReached,
}: VirtualGridProps) => {
  const { t } = useTranslation();
  const membership = useAdvancedMembership();
  const scrollRef = useRef<HTMLDivElement>(null);
  const cols = useColumns();
  const rowCount = Math.ceil(servers.length / cols);

  // eslint-disable-next-line react-hooks/incompatible-library
  const virtualizer = useVirtualizer({
    count: rowCount,
    getScrollElement: () => scrollRef.current,
    estimateSize: () => (density === "compact" ? 104 : 196),
    overscan: 6,
    initialOffset: savedScroll.key === scrollKey ? savedScroll.offset : 0,
    onChange: (instance) => {
      savedScroll.key = scrollKey;
      savedScroll.offset = instance.scrollOffset ?? 0;
    },
  });

  useEffect(() => {
    virtualizer.measure();
  }, [cols, density, virtualizer]);

  const virtualRows = virtualizer.getVirtualItems();
  const lastIndex = virtualRows.at(-1)?.index ?? -1;

  useEffect(() => {
    if (lastIndex >= rowCount - 1 && hasNextPage && !isFetchingNextPage && !isLoadMoreError) {
      onEndReached();
    }
  }, [lastIndex, rowCount, hasNextPage, isFetchingNextPage, isLoadMoreError, onEndReached]);

  return (
    <div
      ref={scrollRef}
      className={cn(
        "flex-1 overflow-y-auto overscroll-contain px-3 sm:px-6 pb-3 transition-opacity duration-150",
        isStale && "opacity-60",
      )}
    >
      <div style={{ height: virtualizer.getTotalSize(), position: "relative", width: "100%" }}>
        {virtualRows.map((vr) => {
          const start = vr.index * cols;
          return (
            <div
              key={vr.key}
              data-index={vr.index}
              ref={virtualizer.measureElement}
              className="grid gap-3 pb-3 absolute top-0 left-0 w-full"
              style={{
                gridTemplateColumns: `repeat(${cols}, minmax(0, 1fr))`,
                transform: `translateY(${vr.start}px)`,
              }}
            >
              {servers.slice(start, start + cols).map((server) => (
                <ServerCard key={server.id} server={server} density={density} membership={membership(server.id)} />
              ))}
            </div>
          );
        })}
      </div>

      {isFetchingNextPage && (
        <div className="flex justify-center py-6">
          <Spinner className="w-6 h-6" />
        </div>
      )}

      {isLoadMoreError && !isFetchingNextPage && (
        <ErrorState compact message={t.toolbar.loadMoreError} onRetry={onRetryLoadMore} />
      )}

      {!isStale && !hasNextPage && servers.length > 0 && (
        <div className="mt-4 py-4 text-center border-t border-surface text-faint text-sm">{t.serverGrid.end}</div>
      )}
    </div>
  );
};

export const ServerGrid = ({
  isEmpty,
  isLoading,
  isError,
  filtersActive,
  onRetry,
  onClearFilters,
  ...grid
}: ServerGridProps) => {
  const { t } = useTranslation();

  if (isLoading) {
    return (
      <div aria-busy="true" className="flex-1 overflow-y-auto px-3 sm:px-6 pb-3">
        <div className="grid grid-cols-1 md:grid-cols-2 xl:grid-cols-3 gap-3">
          {Array.from({ length: 9 }).map((_, i) => (
            <SkeletonCard key={i} />
          ))}
        </div>
      </div>
    );
  }

  if (isError && grid.servers.length === 0) {
    return (
      <div className="flex-1 overflow-y-auto px-3 sm:px-6 pb-3">
        <ErrorState message={t.serverGrid.error} onRetry={onRetry} />
      </div>
    );
  }

  if (isEmpty) {
    return (
      <div className="flex-1 flex flex-col items-center gap-3 py-20 px-3 text-center">
        <SearchX className="w-8 h-8 text-faint" aria-hidden="true" />
        <p className="text-sm text-muted">{filtersActive ? t.toolbar.emptyFiltered : t.serverGrid.empty}</p>
        {filtersActive && (
          <button
            type="button"
            onClick={onClearFilters}
            className="px-4 py-2 rounded-lg text-sm font-medium bg-surface border border-border text-slate-300 hover:border-border-hover"
          >
            {t.toolbar.clearFilters}
          </button>
        )}
      </div>
    );
  }

  return (
    <>
      {isError && <ErrorState compact message={t.serverGrid.error} onRetry={onRetry} />}
      <VirtualGrid {...grid} isStale={grid.isStale || isError} hasNextPage={grid.hasNextPage && !isError} />
    </>
  );
};
