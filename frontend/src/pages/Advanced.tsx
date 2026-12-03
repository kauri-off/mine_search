import { useState } from "react";
import { Link } from "react-router-dom";
import { skipToken, useIsMutating, useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Code } from "@connectrpc/connect";
import { advancedApi, errorCode } from "@/api/client";
import { ErrorState, Spinner } from "@/components";
import { AdvancedChecks } from "@/components/advanced/AdvancedChecks";
import { AdvancedPlayers } from "@/components/advanced/AdvancedPlayers";
import { advancedQueueOptions, updateAdvancedMembership } from "@/hooks/useAdvancedQueue";
import { invalidateServerSummary } from "@/hooks/useServerStream";
import { useTranslation } from "@/i18n";
import { formatAddress, serverPath } from "@/utils/address";

type QueueChange =
  | { kind: "run"; serverIds: number[] }
  | { kind: "remove"; serverId: number }
  | { kind: "stand"; port: number };

type RunIssue =
  | { kind: "failed"; serverId: number; message: string }
  | { kind: "uncertain" | "unsent"; serverId: number };

type RunResult = { issues: RunIssue[]; error?: Code | null };
type RunState = { selectedIds: number[]; result?: RunResult };

const mutationKey = ["advancedQueueChange"];
const runStateKey = ["advancedRunState"];
const MAX_BATCH = 4;
const button = "rounded-lg border border-border bg-surface px-3 py-1.5 text-sm text-slate-300 hover:border-border-hover disabled:opacity-50";

export const Advanced = () => {
  const { t } = useTranslation();
  const a = t.advanced;
  const queryClient = useQueryClient();
  const [playersFor, setPlayersFor] = useState<number>();
  const [developmentPort, setDevelopmentPort] = useState<number>();
  const { data: runState } = useQuery<RunState>({
    queryKey: runStateKey,
    queryFn: skipToken,
    gcTime: Infinity,
  });
  const selected = new Set(runState?.selectedIds);
  const setSelected = (update: (ids: number[]) => number[]) => {
    queryClient.setQueryData<RunState>(runStateKey, (previous) => ({
      ...previous,
      selectedIds: update(previous?.selectedIds ?? []),
    }));
  };
  const queue = useQuery({
    ...advancedQueueOptions,
    select: (data) => data.queue,
  });
  const change = useMutation({
    mutationKey,
    mutationFn: async (command: QueueChange): Promise<RunResult | undefined> => {
      switch (command.kind) {
        case "run": {
          const issues: RunIssue[] = [];
          for (let offset = 0; offset < command.serverIds.length; offset += MAX_BATCH) {
            const batch = command.serverIds.slice(offset, offset + MAX_BATCH);
            try {
              const { failures } = await advancedApi.run(batch);
              issues.push(...failures.map(({ serverId, message }): RunIssue => ({ kind: "failed", serverId, message })));
            } catch (error) {
              const code = errorCode(error);
              const stoppedBeforeRunning = code === Code.ResourceExhausted;
              if (!stoppedBeforeRunning) {
                issues.push(...batch.map((serverId): RunIssue => ({ kind: "uncertain", serverId })));
              }
              const firstUnsent = stoppedBeforeRunning ? offset : offset + batch.length;
              issues.push(...command.serverIds.slice(firstUnsent).map((serverId): RunIssue => ({ kind: "unsent", serverId })));
              return { issues, error: code };
            }
          }
          return { issues };
        }
        case "remove":
          await advancedApi.remove(command.serverId);
          break;
        case "stand":
          await advancedApi.registerStand(command.port);
          break;
      }
    },
    onSettled: async (result, error, command) => {
      const refresh = [command.kind === "remove" && !error
        ? updateAdvancedMembership(queryClient, command.serverId, false)
        : queryClient.invalidateQueries({
          queryKey: advancedQueueOptions.queryKey,
          refetchType: command.kind === "run" ? "all" : "active",
        })];
      if (command.kind === "run") {
        refresh.push(
          queryClient.invalidateQueries({ queryKey: ["advancedPlayers"] }),
          queryClient.invalidateQueries({ queryKey: ["players"] }),
        );
        for (const id of command.serverIds) {
          refresh.push(
            queryClient.invalidateQueries({ queryKey: ["playerList", id] }),
            invalidateServerSummary(queryClient, id),
          );
        }
      }
      if (command.kind === "remove" && !error) {
        setSelected((ids) => ids.filter((id) => id !== command.serverId));
        setPlayersFor((previous) => previous === command.serverId ? undefined : previous);
      }
      if (command.kind === "stand" && !error) {
        refresh.push(queryClient.invalidateQueries({ queryKey: ["servers"] }));
      }
      await Promise.all(refresh);
      if (result) {
        queryClient.setQueryData<RunState>(runStateKey, {
          result,
          selectedIds: result.issues.filter(({ kind }) => kind !== "uncertain").map(({ serverId }) => serverId),
        });
      }
    },
  });

  const isChanging = useIsMutating({ mutationKey }) > 0;
  const entries = queue.data?.entries ?? [];
  const runnableIds = entries.filter((entry) => entry.canRun).map((entry) => entry.serverId);
  const selectedIds = runnableIds.filter((id) => selected.has(id));
  const showClearSelection = selectedIds.length > 0 && selectedIds.length === runnableIds.length;
  const ports = queue.data?.developmentPorts ?? [];
  const port = developmentPort !== undefined && ports.includes(developmentPort) ? developmentPort : ports[0];
  const disableChanges = isChanging || queue.isFetching || queue.isError;
  const operation = change.variables?.kind;
  const pendingLabels = { run: a.running, remove: a.removing, stand: a.registering };
  const result = isChanging ? undefined : runState?.result;
  const runErrors: Partial<Record<Code, string>> = {
    [Code.Unavailable]: a.runUnavailable,
    [Code.ResourceExhausted]: a.runBusy,
    [Code.Unimplemented]: a.panelUnsupported,
  };
  const runMessage = result?.error === undefined ? a.runPartial
    : (result.error === null ? undefined : runErrors[result.error]) ?? a.runError;
  const errors = { run: a.runError, remove: a.removeError, stand: a.standError };
  const failureText = errorCode(change.error) === Code.Unimplemented ? a.panelUnsupported : operation && errors[operation];

  return (
    <div className="flex-1 overflow-y-auto overscroll-contain">
      <div className="mx-auto max-w-7xl space-y-4 px-3 py-4 sm:px-6 sm:py-5">
        <div className="flex flex-wrap items-center justify-between gap-3">
          <h1 className="text-xl font-semibold">{a.title}</h1>
          <button type="button" className={button} disabled={queue.isFetching || isChanging} onClick={() => queue.refetch()}>
            {a.refresh}
          </button>
        </div>
        {!queue.data && (queue.isPending || queue.fetchStatus !== "idle") && <Spinner />}
        {queue.isError && (
          <ErrorState compact message={errorCode(queue.error) === Code.Unimplemented ? a.panelUnsupported : a.queueError} />
        )}
        {result && (result.issues.length ? (
          <div role="alert" className="text-sm text-red-400">
            <p>{runMessage}</p>
            <ul className="list-inside list-disc">
              {result.issues.map((issue) => {
                const entry = entries.find((item) => item.serverId === issue.serverId);
                const message = issue.kind === "failed" ? issue.message
                  : issue.kind === "uncertain" ? a.runUncertain : a.runUnsent;
                return <li key={issue.serverId}>{entry ? formatAddress(entry.ip, entry.port) : `#${issue.serverId}`} · {message}</li>;
              })}
            </ul>
          </div>
        ) : <p role="status" className="text-sm text-muted">{a.runFinished}</p>)}
        {queue.data && (
          <>
            <section aria-labelledby="advanced-queue" className="space-y-4">
              <div className="flex flex-wrap items-center justify-between gap-3">
                <h2 id="advanced-queue" className="text-sm font-semibold text-slate-300">{a.queue}</h2>
                <div className="flex flex-wrap gap-2">
                  <button
                    type="button"
                    className={button}
                    disabled={disableChanges || runnableIds.length === 0}
                    onClick={() => setSelected(() => showClearSelection ? [] : runnableIds)}
                  >
                    {showClearSelection ? a.clearSelection : a.selectRunnable}
                  </button>
                  <button
                    type="button"
                    className="rounded-lg bg-indigo-600 px-3 py-1.5 text-sm font-medium text-white hover:bg-indigo-500 disabled:opacity-50"
                    disabled={disableChanges || selectedIds.length === 0}
                    onClick={() => change.mutate({ kind: "run", serverIds: selectedIds })}
                  >
                    {change.isPending && operation === "run" ? a.running : a.runSelected(selectedIds.length)}
                  </button>
                </div>
              </div>
              {isChanging && (
                <p role="status" className="text-sm text-muted">
                  {change.isPending && operation ? pendingLabels[operation] : a.updatingQueue}
                </p>
              )}
              {change.isError && <p role="alert" className="text-sm text-red-400">{failureText}</p>}
              {entries.length === 0 && <p className="py-4 text-sm text-faint">{a.emptyQueue}</p>}
              {entries.map((entry) => {
                const id = entry.serverId;
                const address = formatAddress(entry.ip, entry.port);
                const showPlayers = playersFor === id;
                const headingId = `advanced-server-${id}`;
                const playersId = `advanced-players-${id}`;
                return (
                  <article key={id} aria-labelledby={headingId} className="space-y-4 rounded-xl border border-border bg-panel p-4">
                    <div className="flex flex-wrap items-center justify-between gap-3">
                      <div className="flex min-w-0 items-center gap-3">
                        <input
                          type="checkbox"
                          aria-label={`${a.selectTarget} · ${address}`}
                          checked={entry.canRun && selected.has(id)}
                          disabled={disableChanges || !entry.canRun}
                          onChange={(event) => {
                            const checked = event.currentTarget.checked;
                            setSelected((ids) => checked ? [...ids, id] : ids.filter((selectedId) => selectedId !== id));
                          }}
                          className="h-4 w-4 shrink-0 accent-indigo-500"
                        />
                        <div className="min-w-0">
                          <h3 id={headingId} className="break-all font-mono text-sm font-semibold">
                            {entry.developmentOnly ? address : (
                              <Link to={serverPath(id)} className="hover:text-indigo-300">{address}</Link>
                            )}
                          </h3>
                          <p className="text-xs text-muted">
                            {entry.versionName && `${entry.versionName} · `}
                            {entry.canRun ? a.runnable : a.viewOnly}
                          </p>
                        </div>
                      </div>
                      <div className="flex flex-wrap gap-2">
                        <button
                          type="button"
                          aria-expanded={showPlayers}
                          aria-controls={playersId}
                          aria-label={`${a.serverPlayers} · ${address}`}
                          className={button}
                          onClick={() => setPlayersFor(showPlayers ? undefined : id)}
                        >
                          {a.serverPlayers}
                        </button>
                        <button
                          type="button"
                          aria-label={`${a.remove} · ${address}`}
                          disabled={disableChanges}
                          className={button}
                          onClick={() => change.mutate({ kind: "remove", serverId: id })}
                        >
                          {a.remove}
                        </button>
                      </div>
                    </div>
                    <AdvancedChecks checks={entry.checks} />
                    <div id={playersId} hidden={!showPlayers} className="border-t border-border pt-3">
                      {showPlayers && <AdvancedPlayers serverId={id} />}
                    </div>
                  </article>
                );
              })}
            </section>
            {port !== undefined && (
              <form
                className="flex flex-wrap items-center gap-2 rounded-xl border border-border bg-panel p-4"
                onSubmit={(event) => {
                  event.preventDefault();
                  if (!disableChanges) change.mutate({ kind: "stand", port });
                }}
              >
                <label className="flex flex-wrap items-center gap-2 text-sm text-muted">
                  {a.developmentPort}
                  <select
                    value={port}
                    disabled={disableChanges}
                    onChange={(event) => setDevelopmentPort(Number(event.currentTarget.value))}
                    className="rounded-lg border border-border bg-surface px-2 py-1.5 font-mono"
                  >
                    {ports.map((option) => <option key={option} value={option}>{option}</option>)}
                  </select>
                </label>
                <button type="submit" className={button} disabled={disableChanges}>{a.registerStand}</button>
              </form>
            )}
          </>
        )}
      </div>
    </div>
  );
};
