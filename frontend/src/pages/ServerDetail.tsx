import { lazy, Suspense, useState } from "react";
import { useParams, useNavigate } from "react-router-dom";
import { useIsMutating, useQuery, useMutation, useQueryClient } from "@tanstack/react-query";
import type { InfiniteData } from "@tanstack/react-query";
import { Code } from "@connectrpc/connect";
import { ArrowLeft } from "lucide-react";
import { toast } from "sonner";
import type {
  PlayerResponse,
  ServerInfoResponse,
  ServerListPage,
  UpdatePlayerRequest,
  UpdateServerRequest,
  OverwriteServerRequest,
} from "@/types";
import { errorCode, serverApi } from "@/api/client";
import { buildChartData, buildFlagUpdate, buildJoinStatusUpdate } from "@/utils/serverDetailHelpers";
import { useTranslation } from "@/i18n";
import { ServerInfoCard } from "@/components/serverDetail/ServerInfoCard";
import { ServerSummaryCard } from "@/components/serverDetail/ServerSummaryCard";
import { HtmlCard } from "@/components/serverDetail/HtmlCard";
import { PlayersTable } from "@/components/serverDetail/PlayersTable";
import { ErrorState, Spinner } from "@/components";
import { invalidateServerSummary, playerWriteKey, serverSummaryKey, serverUpdateKey, useServerStream } from "@/hooks/useServerStream";

const OnlineGraph = lazy(() =>
  import("@/components/serverDetail/OnlineGraph").then((m) => ({ default: m.OnlineGraph })),
);

const STALE_MS = 10 * 60 * 1000;

const ServerDetailView = ({ id }: { id: number }) => {
  const { t, lang } = useTranslation();
  const navigate = useNavigate();
  const queryClient = useQueryClient();
  const [isEditing, setIsEditing] = useState(false);
  const { isPinging, isMissing, startPing, stopPing } = useServerStream(id);

  const findCachedServer = () => {
    for (const query of queryClient.getQueryCache().findAll({ queryKey: ["servers"] })) {
      const data = query.state.data as InfiniteData<ServerListPage> | undefined;
      const hit = data?.pages.flatMap((page) => page.servers).find((s) => s.id === id);
      if (hit) return { server: hit, updatedAt: query.state.dataUpdatedAt };
    }
    return undefined;
  };

  const info = useQuery({
    queryKey: ["server", id],
    queryFn: () => serverApi.fetchServerInfo(id),
    enabled: !isMissing,
    staleTime: STALE_MS,
    initialData: () => findCachedServer()?.server,
    initialDataUpdatedAt: () => findCachedServer()?.updatedAt,
  });
  const serverNotFound = isMissing || errorCode(info.error) === Code.NotFound;
  const server = serverNotFound ? undefined : info.data;
  const serverId = server?.id;
  const playersKey = ["playerList", serverId];
  const summaryKey = serverSummaryKey(serverId);

  const summary = useQuery({
    queryKey: summaryKey,
    queryFn: ({ signal }) => serverApi.fetchServerSummary(serverId!, signal),
    enabled: serverId !== undefined,
    staleTime: STALE_MS,
  });

  const history = useQuery({
    queryKey: ["serverData", serverId],
    queryFn: () => serverApi.fetchServerSnapshots({ server_id: serverId!, limit: 100 }),
    enabled: serverId !== undefined,
    staleTime: STALE_MS,
  });

  const players = useQuery({
    queryKey: playersKey,
    queryFn: () => serverApi.fetchPlayerList({ server_id: serverId! }),
    enabled: serverId !== undefined,
    staleTime: STALE_MS,
  });

  const pingMutation = useMutation({ mutationFn: serverApi.pingServer });

  const updateMutation = useMutation({
    mutationKey: serverUpdateKey(id),
    mutationFn: (body: UpdateServerRequest) => serverApi.updateServer(body),
    onMutate: async (body) => {
      await queryClient.cancelQueries({ queryKey: ["server", id] });
      const previous = queryClient.getQueryData<ServerInfoResponse>(["server", id]);
      queryClient.setQueryData<ServerInfoResponse>(["server", id], (old) =>
        old && {
          ...old,
          ...(body.is_checked !== null && { is_checked: body.is_checked }),
          ...(body.join_status !== null && { join_status: body.join_status }),
          ...(body.is_crashed !== null && { is_crashed: body.is_crashed }),
        },
      );
      return { previous };
    },
    onError: (_err, _body, context) => {
      if (context?.previous) queryClient.setQueryData(["server", id], context.previous);
      toast.error(t.feedback.updateError);
    },
    onSettled: () => {
      if (queryClient.isMutating({ mutationKey: serverUpdateKey(id) }) === 1) {
        queryClient.invalidateQueries({ queryKey: ["server", id] });
      }
    },
  });

  const deleteMutation = useMutation({
    mutationFn: (id: number) => serverApi.deleteServer({ id }),
    onSuccess: (_data, id) => {
      queryClient.setQueriesData<InfiniteData<ServerListPage>>({ queryKey: ["servers"] }, (old) =>
        old && { ...old, pages: old.pages.map((page) => ({ ...page, servers: page.servers.filter((s) => s.id !== id) })) },
      );
      queryClient.invalidateQueries({ queryKey: ["servers"] });
      queryClient.invalidateQueries({ queryKey: ["stats"] });
      queryClient.removeQueries({ queryKey: ["server", id] });
      queryClient.removeQueries({ queryKey: serverSummaryKey(id) });
    },
    onError: () => toast.error(t.feedback.deleteError),
  });

  const invalidatePlayerQueries = () => Promise.all([
    queryClient.invalidateQueries({ queryKey: ["players"] }),
    queryClient.invalidateQueries({ queryKey: ["advancedPlayers", id] }),
    invalidateServerSummary(queryClient, serverId!),
  ]);

  const isUpdatingPlayer = useIsMutating({ mutationKey: playerWriteKey(id) }) > 0;
  const updatePlayerMutation = useMutation({
    mutationKey: playerWriteKey(id),
    mutationFn: (body: UpdatePlayerRequest) => serverApi.updatePlayer(body),
    onMutate: async (body) => {
      await queryClient.cancelQueries({ queryKey: playersKey });
      const previous = queryClient.getQueryData<PlayerResponse[]>(playersKey);
      queryClient.setQueryData<PlayerResponse[]>(playersKey, (old) =>
        old?.map((p) => (p.id === body.id ? { ...p, status: body.status } : p)),
      );
      return { previous };
    },
    onError: (_err, _body, context) => {
      if (context?.previous) queryClient.setQueryData(playersKey, context.previous);
      toast.error(t.feedback.playerUpdateError);
    },
    onSuccess: invalidatePlayerQueries,
  });

  const deletePlayerMutation = useMutation({
    mutationFn: (id: number) => serverApi.deletePlayer({ id }),
    onMutate: async (id) => {
      await queryClient.cancelQueries({ queryKey: playersKey });
      const previous = queryClient.getQueryData<PlayerResponse[]>(playersKey);
      queryClient.setQueryData<PlayerResponse[]>(playersKey, (old) => old?.filter((p) => p.id !== id));
      return { previous };
    },
    onError: (_err, _id, context) => {
      if (context?.previous) queryClient.setQueryData(playersKey, context.previous);
      toast.error(t.feedback.playerDeleteError);
    },
    onSuccess: invalidatePlayerQueries,
  });

  const overwriteMutation = useMutation({
    mutationFn: (body: OverwriteServerRequest) => serverApi.overwriteServer(body),
    onSuccess: () => {
      setIsEditing(false);
      toast.success(t.feedback.saved);
      queryClient.invalidateQueries({ queryKey: ["server", id] });
      queryClient.invalidateQueries({ queryKey: ["servers"] });
    },
  });

  const chartData = history.data ? buildChartData(history.data, lang) : undefined;

  const content = () => {
    if (serverNotFound) {
      return <div className="text-muted text-center mt-20">{t.serverDetail.notFound}</div>;
    }
    if (info.isLoading) {
      return (
        <div className="flex items-center justify-center mt-20">
          <Spinner className="w-8 h-8" />
        </div>
      );
    }
    if (!server) {
      if (!info.isError) {
        return <div className="text-muted text-center mt-20">{t.serverDetail.notFound}</div>;
      }
      return <ErrorState message={t.feedback.loadError} onRetry={() => info.refetch()} />;
    }
    return (
      <div className="grid grid-cols-1 lg:grid-cols-3 gap-5">
        <div className="lg:col-span-1 space-y-4 min-w-0">
          <ServerInfoCard
            server={server}
            isPinging={isPinging}
            isDeletePending={deleteMutation.isPending}
            isEditing={isEditing}
            isEditPending={overwriteMutation.isPending}
            editError={overwriteMutation.isError ? t.serverInfo.editError : null}
            onFlagToggle={(field) => updateMutation.mutate(buildFlagUpdate(server.id, field, server[field]))}
            onJoinStatusChange={(status) => updateMutation.mutate(buildJoinStatusUpdate(server.id, status))}
            onPing={(workerId, withConnection) => {
              startPing();
              pingMutation.mutate(
                { server_id: server.id, with_connection: withConnection, worker_id: workerId },
                {
                  onError: () => {
                    stopPing();
                    toast.error(t.feedback.pingError);
                  },
                },
              );
            }}
            onDeleteConfirm={() => deleteMutation.mutate(server.id, { onSuccess: () => navigate("/") })}
            onEditStart={() => {
              overwriteMutation.reset();
              setIsEditing(true);
            }}
            onEditSave={(data) => overwriteMutation.mutate(data)}
            onEditCancel={() => setIsEditing(false)}
          />
          <HtmlCard title="MOTD" html={server.description_html} />
          {server.disconnect_reason_html && (
            <HtmlCard title={t.serverDetail.disconnectReason} html={server.disconnect_reason_html} />
          )}
        </div>

        <div className="lg:col-span-2 space-y-4 min-w-0">
          <ServerSummaryCard
            summary={summary.data}
            isLoading={summary.isPending}
            isError={summary.isError}
            onRetry={() => summary.refetch()}
          />
          <Suspense fallback={<div className="bg-panel border border-border rounded-xl h-80" />}>
            <OnlineGraph
              data={chartData}
              isLoading={history.isPending}
              isError={history.isError}
              onRetry={() => history.refetch()}
            />
          </Suspense>
          <PlayersTable
            players={players.data}
            isLoading={players.isPending}
            isError={players.isError}
            isUpdatingStatus={isUpdatingPlayer}
            onRetry={() => players.refetch()}
            onUpdateStatus={(id, status) => updatePlayerMutation.mutate({ id, status })}
            onDeletePlayer={(id) => deletePlayerMutation.mutate(id)}
          />
        </div>
      </div>
    );
  };

  return (
    <div className="flex-1 overflow-y-auto overscroll-contain">
      <div className="px-3 py-3 sm:px-6 sm:py-5 max-w-7xl mx-auto">
        <button
          type="button"
          onClick={() => navigate(-1)}
          className="inline-flex items-center gap-1.5 text-sm text-muted hover:text-slate-300 mb-5"
        >
          <ArrowLeft className="w-4 h-4" />
          {t.serverDetail.back}
        </button>
        {content()}
      </div>
    </div>
  );
};

export const ServerDetail = () => {
  const { serverId } = useParams<{ serverId: string }>();
  const id = Number(serverId);
  const { t } = useTranslation();
  if (!serverId || !/^[1-9]\d*$/.test(serverId) || id > 2_147_483_647) {
    return <div className="text-muted text-center mt-20">{t.serverDetail.notFound}</div>;
  }
  return <ServerDetailView key={id} id={id} />;
};
