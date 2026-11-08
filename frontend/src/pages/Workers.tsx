import { useQuery } from "@tanstack/react-query";
import { workerApi } from "@/api/client";
import { ErrorState, Spinner } from "@/components";
import { WorkerCard } from "@/components/workers/WorkerCard";
import { useTranslation } from "@/i18n";

export const Workers = () => {
  const { t } = useTranslation();
  const { data: workers, isLoading, isError, refetch } = useQuery({
    queryKey: ["workers"],
    queryFn: workerApi.listWorkers,
    refetchInterval: 3000,
  });

  const body = () => {
    if (isLoading) {
      return (
        <div className="flex justify-center py-16">
          <Spinner className="w-8 h-8" />
        </div>
      );
    }
    if (isError && !workers) return <ErrorState message={t.feedback.workersError} onRetry={() => refetch()} />;
    if (!workers || workers.length === 0) return <p className="text-sm text-muted">{t.workers.empty}</p>;
    return (
      <div className="grid grid-cols-1 md:grid-cols-2 xl:grid-cols-3 gap-4">
        {workers.map((w) => (
          <WorkerCard key={w.workerId} worker={w} />
        ))}
      </div>
    );
  };

  return (
    <div className="flex-1 overflow-y-auto overscroll-contain p-4 md:p-6">
      <h1 className="text-lg font-semibold text-slate-100 mb-4">{t.workers.title}</h1>
      {body()}
    </div>
  );
};
