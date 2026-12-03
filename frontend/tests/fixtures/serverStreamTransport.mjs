import assert from "node:assert/strict";
import { Code, ConnectError } from "@connectrpc/connect";

export const streams = [];
export const errorCode = (error) => error instanceof ConnectError ? error.code : null;
export const logout = () => assert.fail("unexpected logout");

export const first = {
  id: 1,
  ip: "192.0.2.1",
  port: 25565,
  online: 2,
  max: 10,
  version_name: "1.21",
  protocol: 767,
  license: false,
  disconnect_reason_html: null,
  updated: "2026-01-01T00:00:00Z",
  description_html: "Test server",
  was_online: true,
  is_checked: false,
  join_status: "Undetermined",
  is_crashed: false,
  requires_mods: false,
  favicon: null,
  ping: 20n,
};
export const second = { ...first, port: 25566, id: 2 };
export const firstSummary = {
  $typeName: "api.ServerSummary",
  serverId: first.id,
  firstSeen: first.updated,
  knownPlayers: 1234n,
  adminPlayers: 3n,
  samples: 2n,
  peakOnline: 3,
  avgOnline: 1.5,
  firstSampleAt: "2026-01-02T00:00:00Z",
  lastSampleAt: "2026-01-03T00:00:00Z",
};
export const emptySummary = {
  $typeName: "api.ServerSummary",
  serverId: second.id,
  firstSeen: second.updated,
  knownPlayers: 0n,
  adminPlayers: 0n,
  samples: 0n,
  peakOnline: 0,
  avgOnline: 0,
};
export const workerApi = {
  listWorkers: async () => [{ workerId: "test-worker", name: "Test worker", online: true }],
};

async function unexpectedMutation() {
  assert.fail("unexpected mutation");
}

export const advancedApi = {
  list: async () => ({ entries: [], developmentPorts: [] }),
  promote: unexpectedMutation,
  listPlayers: async () => [],
  setPermission: unexpectedMutation,
};

export const serverApi = {
  fetchServerInfo: async (serverId) => [first, second].find((server) => server.id === serverId),
  fetchServerSnapshots: async () => [],
  fetchServerSummary: async (id) => id === first.id ? firstSummary : emptySummary,
  fetchPlayerList: async () => [],
  updatePlayer: unexpectedMutation,
  deletePlayer: unexpectedMutation,
  deleteServer: unexpectedMutation,
  pingServer: unexpectedMutation,
  streamServerInfo(serverId, signal) {
    let read;

    function finish() {
      read?.resolve({ done: true });
      read = undefined;
    }

    signal.addEventListener("abort", finish, { once: true });
    streams.push({
      serverId,
      signal,
      push(value) {
        assert.ok(read, "stream must be waiting for a response");
        read.resolve({ value, done: false });
        read = undefined;
      },
      disconnect(code = Code.Unavailable) {
        assert.ok(read, "stream must be waiting before disconnect");
        read.reject(new ConnectError("synthetic disconnect", code));
        read = undefined;
      },
    });

    return {
      [Symbol.asyncIterator]() {
        return this;
      },
      next() {
        if (signal.aborted) return Promise.resolve({ done: true });
        read = Promise.withResolvers();
        return read.promise;
      },
      return() {
        finish();
        return Promise.resolve({ done: true });
      },
    };
  },
};
