import { lazy, Suspense, useState } from "react";
import { useParams, useNavigate } from "react-router-dom";
import { useIsMutating, useQuery, useMutation, useMutationState, useQueryClient } from "@tanstack/react-query";
import type { InfiniteData } from "@tanstack/react-query";
import { Code } from "@connectrpc/connect";
import { ArrowLeft } from "lucide-react";
import { toast } from "sonner";
import type {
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
import { playerWriteKey, refreshPlayerQueries, refreshProbeEvidence, refreshServerQuery, serverSummaryKey, serverUpdateKey, useServerStream } from "@/hooks/useServerStream";

const OnlineGraph = lazy(() =>
  import("@/components/serverDetail/OnlineGraph").then((m) => ({ default: m.OnlineGraph })),
);

type Roster = Awaited<ReturnType<typeof serverApi.fetchPlayerList>>;
type PermissionRefresh = Parameters<typeof serverApi.refreshProbePermissions>[0];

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
    queryFn: ({ signal }) => serverApi.fetchServerInfo(id, signal),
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
    refetchOnMount: "always",
  });

  const history = useQuery({
    queryKey: ["serverData", serverId],
    queryFn: () => serverApi.fetchServerSnapshots({ server_id: serverId!, limit: 100 }),
    enabled: serverId !== undefined,
    staleTime: STALE_MS,
  });

  const players = useQuery({
    queryKey: playersKey,
    queryFn: ({ signal }) => serverApi.fetchPlayerList({ server_id: serverId! }, signal),
    enabled: serverId !== undefined,
    staleTime: STALE_MS,
    refetchOnMount: "always",
  });

  const pingMutation = useMutation({ mutationFn: serverApi.pingServer });

  const advancedPingKey = ["advancedPing", id];
  const isAdvancedPinging = useIsMutating({ mutationKey: advancedPingKey }) > 0;
  const advancedPingMutation = useMutation({
    mutationKey: advancedPingKey,
    mutationFn: (workerId: string) => serverApi.pingServerAdvanced(id, workerId),
    onSuccess: () => refreshProbeEvidence(queryClient, id),
    onError: () => toast.error(t.advancedPing.error),
  });

  const permissionsKey = ["probePermissions", id];
  const pendingPermissionRequests = useMutationState({
    filters: { mutationKey: permissionsKey, status: "pending", exact: true },
    select: (mutation) => mutation.state.variables as PermissionRefresh,
  });
  const refreshingNames = new Set(pendingPermissionRequests
    .filter((request) => request.addressRevision === server?.address_revision)
    .flatMap((request) => request.names));
  const isCurrentPermissionAddress = (request: PermissionRefresh) =>
    queryClient.getQueryData<ServerInfoResponse>(["server", request.serverId])?.address_revision === request.addressRevision;
  const refreshPermissions = useMutation({
    mutationKey: permissionsKey,
    mutationFn: serverApi.refreshProbePermissions,
    onSuccess: ({ observedProfiles, attemptedProfiles }, request) => {
      if (!isCurrentPermissionAddress(request)) return;
      if (observedProfiles < attemptedProfiles) toast.error(t.permissionRefresh.incomplete);
      if (observedProfiles > 0) return refreshServerQuery(queryClient, ["playerList", request.serverId]);
    },
    onError: (_error, request) => {
      if (isCurrentPermissionAddress(request)) toast.error(t.permissionRefresh.error);
    },
  });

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
      queryClient.removeQueries({ queryKey: ["playerList", id] });
    },
    onError: () => toast.error(t.feedback.deleteError),
  });

  const invalidatePlayerQueries = () => refreshPlayerQueries(queryClient, id);

  const isUpdatingPlayer = useIsMutating({ mutationKey: playerWriteKey(id) }) > 0;
  const updatePlayerMutation = useMutation({
    mutationKey: playerWriteKey(id),
    mutationFn: (body: UpdatePlayerRequest) => serverApi.updatePlayer(body),
    onMutate: async (body) => {
      await queryClient.cancelQueries({ queryKey: playersKey });
      const previousStatus = queryClient.getQueryData<Roster>(playersKey)?.players
        .find((player) => player.id === body.id)?.status;
      queryClient.setQueryData<Roster>(playersKey, (old) =>
        old && { ...old, players: old.players.map((p) => (p.id === body.id ? { ...p, status: body.status } : p)) },
      );
      return { previousStatus };
    },
    onError: (_err, body, context) => {
      const previousStatus = context?.previousStatus;
      if (previousStatus !== undefined) {
        queryClient.setQueryData<Roster>(playersKey, (roster) => roster && {
          ...roster,
          players: roster.players.map((player) => player.id === body.id && player.status === body.status
            ? { ...player, status: previousStatus }
            : player),
        });
      }
      toast.error(t.feedback.playerUpdateError);
      return invalidatePlayerQueries();
    },
    onSuccess: (_response, body) => refreshPlayerQueries(queryClient, id, body),
  });

  const deletePlayerMutation = useMutation({
    mutationFn: (id: number) => serverApi.deletePlayer({ id }),
    onMutate: async (id) => {
      await queryClient.cancelQueries({ queryKey: playersKey });
      queryClient.setQueryData<Roster>(playersKey, (old) =>
        old && { ...old, players: old.players.filter((p) => p.id !== id) },
      );
    },
    onError: () => toast.error(t.feedback.playerDeleteError),
    onSettled: invalidatePlayerQueries,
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
            isAdvancedPinging={isAdvancedPinging}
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
            onAdvancedPing={(workerId) => advancedPingMutation.mutate(workerId)}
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
            key={`${server.ip}:${server.port}/${server.address_revision}`}
            players={players.data?.players}
            probeProfiles={players.data?.probeProfiles}
            isLoading={players.isPending}
            isError={players.isError}
            isUpdatingStatus={isUpdatingPlayer}
            refreshingNames={refreshingNames}
            onRetry={() => players.refetch()}
            onUpdateStatus={(id, status) => updatePlayerMutation.mutate({ id, status })}
            onDeletePlayer={(id) => deletePlayerMutation.mutate(id)}
            onRefreshPermissions={(workerId, names) => refreshPermissions.mutate({
              serverId: server.id,
              addressRevision: server.address_revision,
              workerId,
              names,
            })}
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
