import { queryOptions, useQuery, type QueryClient } from "@tanstack/react-query";
import { Code } from "@connectrpc/connect";
import { advancedApi, errorCode } from "@/api/client";
import type { AdvancedQueue } from "@/gen/api_pb";

type AdvancedQueueData = {
  queue?: AdvancedQueue;
  serverIds: ReadonlySet<number>;
};

export const advancedQueueOptions = queryOptions({
  queryKey: ["advanced"],
  queryFn: async ({ signal }): Promise<AdvancedQueueData> => {
    const queue = await advancedApi.list(signal);
    return { queue, serverIds: new Set(queue.entries.map(({ serverId }) => serverId)) };
  },
  retry: (count, error) => count < 1 && errorCode(error) !== Code.Unimplemented,
});

export type AdvancedMembership = "queued" | "loading" | "available";

export function useAdvancedMembership() {
  const { data, isPending, fetchStatus } = useQuery(advancedQueueOptions);
  const isLoading = !data?.queue && (isPending || fetchStatus !== "idle");
  return (serverId: number): AdvancedMembership => {
    if (data?.serverIds.has(serverId)) return "queued";
    return isLoading ? "loading" : "available";
  };
}

export async function updateAdvancedMembership(queryClient: QueryClient, serverId: number, enrolled: boolean) {
  const { queryKey } = advancedQueueOptions;
  await queryClient.cancelQueries({ queryKey });
  queryClient.setQueryData(queryKey, (previous) => {
    const serverIds = new Set(previous?.serverIds);
    if (enrolled) serverIds.add(serverId);
    else serverIds.delete(serverId);
    const queue = previous?.queue;
    return {
      queue: queue && !enrolled
        ? { ...queue, entries: queue.entries.filter((entry) => entry.serverId !== serverId) }
        : queue,
      serverIds,
    };
  });
  await queryClient.invalidateQueries({ queryKey });
}
