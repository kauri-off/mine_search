import { useCallback, useEffect, useRef, useState } from "react";
import { replaceEqualDeep, useQueryClient, type QueryClient } from "@tanstack/react-query";
import { Code } from "@connectrpc/connect";
import { errorCode, serverApi } from "@/api/client";
import type { ServerInfoResponse, UpdatePlayerRequest } from "@/types";

const PING_FALLBACK_MS = 15_000;
const RECONNECT_MS = 2000;

export const serverUpdateKey = (serverId: number) => ["server-update", serverId];
export const serverSummaryKey = (serverId: number | undefined) => ["serverSummary", serverId];
export const playerWriteKey = (serverId: number) => ["serverPlayerWrite", serverId];

export async function refreshServerQuery(queryClient: QueryClient, queryKey: readonly unknown[]) {
  await queryClient.cancelQueries({ queryKey });
  await queryClient.invalidateQueries({ queryKey });
}

export function refreshProbeEvidence(queryClient: QueryClient, serverId: number) {
  return Promise.all([
    refreshServerQuery(queryClient, serverSummaryKey(serverId)),
    refreshServerQuery(queryClient, ["playerList", serverId]),
  ]);
}

export async function refreshPlayerQueries(
  queryClient: QueryClient,
  serverId: number,
  confirmedRole?: UpdatePlayerRequest,
) {
  const rosterKey = ["playerList", serverId];
  const keys = [rosterKey, ["players"]];
  await Promise.all(keys.map((queryKey) => queryClient.cancelQueries({ queryKey })));
  if (confirmedRole) {
    queryClient.setQueryData<Awaited<ReturnType<typeof serverApi.fetchPlayerList>>>(rosterKey, (roster) =>
      roster && {
        ...roster,
        players: roster.players.map((player) =>
          player.id === confirmedRole.id ? { ...player, status: confirmedRole.status } : player),
      },
    );
  }
  await Promise.all([
    ...keys.map((queryKey) => queryClient.invalidateQueries({ queryKey })),
    refreshServerQuery(queryClient, serverSummaryKey(serverId)),
  ]);
}

export function useServerStream(serverId: number) {
  const queryClient = useQueryClient();
  const [isPinging, setIsPinging] = useState(false);
  const [missingId, setMissingId] = useState<number>();
  const timer = useRef<ReturnType<typeof setTimeout> | null>(null);

  const stopPing = useCallback(() => {
    if (timer.current) clearTimeout(timer.current);
    timer.current = null;
    setIsPinging(false);
  }, []);

  const startPing = useCallback(() => {
    setIsPinging(true);
    if (timer.current) clearTimeout(timer.current);
    timer.current = setTimeout(stopPing, PING_FALLBACK_MS);
  }, [stopPing]);

  useEffect(() => {
    const controller = new AbortController();
    const { signal } = controller;
    let lastInfo: ServerInfoResponse | undefined;

    (async () => {
      while (!signal.aborted) {
        try {
          let isSnapshot = true;
          for await (const { advancedPingUpdate, probePermissionsUpdate, ...info } of serverApi.streamServerInfo(serverId, signal)) {
            if (signal.aborted) return;
            const isUpdate = lastInfo !== undefined &&
              (!isSnapshot || replaceEqualDeep(lastInfo, info) !== lastInfo);
            const previous = lastInfo ?? queryClient.getQueryData<ServerInfoResponse>(["server", serverId]);
            const addressChanged = previous !== undefined && (previous.ip !== info.ip ||
              previous.port !== info.port || previous.address_revision !== info.address_revision);
            isSnapshot = false;
            lastInfo = info;

            if (queryClient.isMutating({ mutationKey: serverUpdateKey(serverId) }) === 0) {
              queryClient.setQueryData<ServerInfoResponse>(["server", serverId], info);
            }
            if (addressChanged || (isUpdate && !advancedPingUpdate && !probePermissionsUpdate)) {
              void queryClient.invalidateQueries({ queryKey: ["serverData", info.id] });
              stopPing();
            }
            if (addressChanged) {
              void queryClient.resetQueries({ queryKey: ["playerList", info.id] });
              void queryClient.resetQueries({ queryKey: serverSummaryKey(info.id) });
            } else if (probePermissionsUpdate) {
              void refreshServerQuery(queryClient, ["playerList", info.id]);
            } else {
              void refreshProbeEvidence(queryClient, info.id);
            }
          }
        } catch (e) {
          if (signal.aborted) return;
          if (errorCode(e) === Code.NotFound) {
            setMissingId(serverId);
            void queryClient.invalidateQueries({ queryKey: ["server", serverId], refetchType: "none" });
            void queryClient.invalidateQueries({ queryKey: ["servers"] });
            stopPing();
            return;
          }
        }
        if (signal.aborted) return;
        await new Promise((resolve) => setTimeout(resolve, RECONNECT_MS));
      }
    })();

    return () => {
      controller.abort();
      if (timer.current) clearTimeout(timer.current);
      timer.current = null;
    };
  }, [serverId, queryClient, stopPing]);

  return { isPinging, isMissing: missingId === serverId, startPing, stopPing };
}
