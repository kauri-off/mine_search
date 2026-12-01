import assert from "node:assert/strict";
import { Code, ConnectError } from "@connectrpc/connect";

export const streams = [];
export const errorCode = (error) => error instanceof ConnectError ? error.code : null;
export const logout = () => assert.fail("unexpected logout");
export const systemApi = {
  triggerUpdate: async () => assert.fail("unexpected update"),
  ping: async () => assert.fail("unexpected liveness check"),
};

export const first = {
  id: 1,
  ip: "192.0.2.1:25565",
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
export const second = { ...first, ip: "192.0.2.2:25565", id: 2 };
export const workerApi = {
  listWorkers: async () => [{ workerId: "test-worker", name: "Test worker", online: true }],
};

async function unexpectedMutation() {
  assert.fail("unexpected mutation");
}

export const serverApi = {
  fetchServerInfo: async (ip) => [first, second].find((server) => server.ip === ip),
  fetchServerSnapshots: async () => [],
  fetchPlayerList: async () => [],
  deleteServer: unexpectedMutation,
  pingServer: unexpectedMutation,
  streamServerInfo(ip, signal) {
    let read;

    function finish() {
      read?.resolve({ done: true });
      read = undefined;
    }

    signal.addEventListener("abort", finish, { once: true });
    streams.push({
      ip,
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
