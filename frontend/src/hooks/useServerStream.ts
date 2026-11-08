import { useCallback, useEffect, useRef, useState } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { Code } from "@connectrpc/connect";
import { errorCode, serverApi } from "@/api/client";
import type { ServerInfoResponse } from "@/types";

const PING_FALLBACK_MS = 15_000;
const RECONNECT_MS = 2000;

export const serverUpdateKey = (ip: string) => ["server-update", ip];

export function useServerStream(ip: string) {
  const queryClient = useQueryClient();
  const [isPinging, setIsPinging] = useState(false);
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
    let cancelled = false;
    let firstPush = true;

    (async () => {
      while (!cancelled) {
        try {
          for await (const info of serverApi.streamServerInfo(ip, controller.signal)) {
            if (queryClient.isMutating({ mutationKey: serverUpdateKey(ip) }) === 0) {
              queryClient.setQueryData<ServerInfoResponse>(["server", ip], info);
            }
            if (firstPush) {
              firstPush = false;
              continue;
            }
            queryClient.invalidateQueries({ queryKey: ["serverData", info.id] });
            queryClient.invalidateQueries({ queryKey: ["playerList", info.id] });
            stopPing();
          }
        } catch (e) {
          if (errorCode(e) === Code.NotFound) return;
        }
        if (cancelled) return;
        await new Promise((resolve) => setTimeout(resolve, RECONNECT_MS));
      }
    })();

    return () => {
      cancelled = true;
      controller.abort();
      if (timer.current) clearTimeout(timer.current);
      timer.current = null;
    };
  }, [ip, queryClient, stopPing]);

  return { isPinging, startPing, stopPing };
}
