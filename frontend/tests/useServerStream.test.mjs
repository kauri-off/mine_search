import assert from "node:assert/strict";
import { registerHooks } from "node:module";
import { test } from "node:test";
import { Code } from "@connectrpc/connect";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { JSDOM } from "jsdom";
import { act, createElement } from "react";
import { flushSync } from "react-dom";
import { createRoot } from "react-dom/client";
import { first, second, streams } from "./fixtures/serverStreamTransport.mjs";

const transport = new URL("./fixtures/serverStreamTransport.mjs", import.meta.url).href;
const loaderHooks = registerHooks({
  resolve(specifier, context, nextResolve) {
    if (specifier === "@/api/client") return { url: transport, shortCircuit: true };
    return nextResolve(specifier, context);
  },
});
const { useServerStream, serverUpdateKey } = await import("../src/hooks/useServerStream.ts");
loaderHooks.deregister();

const serverKey = (server) => ["server", server.id];
const historyKey = (server) => ["serverData", server.id];
const playersKey = (server) => ["playerList", server.id];

async function mount(t) {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  streams.length = 0;
  const dom = new JSDOM("<div id='root'></div>");
  globalThis.window = dom.window;
  globalThis.document = dom.window.document;
  globalThis.IS_REACT_ACT_ENVIRONMENT = true;
  const queryClient = new QueryClient({ defaultOptions: { queries: { gcTime: Infinity } } });
  const root = createRoot(document.getElementById("root"));
  let state;

  function Detail({ serverId }) {
    state = useServerStream(serverId);
    return null;
  }

  function render(serverId) {
    root.render(createElement(QueryClientProvider, { client: queryClient },
      createElement(Detail, { key: serverId, serverId })));
  }

  t.after(async () => {
    await act(async () => root.unmount());
    queryClient.clear();
    dom.window.close();
    delete globalThis.window;
    delete globalThis.document;
    delete globalThis.IS_REACT_ACT_ENVIRONMENT;
  });
  queryClient.setQueryData(historyKey(first), []);
  queryClient.setQueryData(playersKey(first), []);
  await act(async () => render(first.id));
  assert.equal(streams.length, 1);
  await act(async () => streams[0].push(first));
  return { queryClient, render, state: () => state };
}

async function reconnect(t) {
  await act(async () => streams[0].disconnect());
  await act(async () => t.mock.timers.tick(1999));
  assert.equal(streams.length, 1);
  await act(async () => t.mock.timers.tick(1));
  assert.equal(streams.length, 2);
  assert.equal(streams[1].serverId, first.id);
  return streams[1];
}

function relatedQueriesInvalidated(queryClient) {
  return [historyKey(first), playersKey(first)].map((key) =>
    queryClient.getQueryState(key).isInvalidated,
  );
}

test("a buffered frame cannot update caches after navigation cleans up the stream", { timeout: 2000 }, async (t) => {
  const { queryClient, render, state } = await mount(t);
  const oldStream = streams[0];
  queryClient.setQueryData(playersKey(first), []);
  assert.deepEqual(queryClient.getQueryData(serverKey(first)), first);
  await act(async () => state().startPing());
  assert.equal(state().isPinging, true);

  await act(async () => {
    flushSync(() => {
      oldStream.push({ ...first, online: 3 });
      queryClient.removeQueries({ queryKey: serverKey(first) });
      render(second.id);
    });
    assert.equal(oldStream.signal.aborted, true);
    assert.equal(streams.length, 2);
    assert.equal(streams[1].serverId, second.id);
    streams[1].push(second);
  });

  assert.equal(state().isPinging, false);
  assert.deepEqual(queryClient.getQueryData(serverKey(second)), second);
  assert.deepEqual({
    previousServer: queryClient.getQueryData(serverKey(first)),
    relatedQueriesInvalidated: relatedQueriesInvalidated(queryClient),
  }, {
    previousServer: undefined,
    relatedQueriesInvalidated: [false, false],
  });
});

test("an unchanged reconnect snapshot reloads the roster and waits for a live update", { timeout: 2000 }, async (t) => {
  const { queryClient, state } = await mount(t);
  await act(async () => state().startPing());
  const stream = await reconnect(t);
  assert.equal(state().isPinging, true);
  queryClient.removeQueries({ queryKey: serverKey(first) });

  await act(async () => stream.push({ ...first }));
  assert.deepEqual(queryClient.getQueryData(serverKey(first)), first);
  assert.equal(state().isPinging, true);
  assert.deepEqual(relatedQueriesInvalidated(queryClient), [false, true]);

  await act(async () => stream.push({ ...first }));
  assert.equal(state().isPinging, false);
  assert.deepEqual(relatedQueriesInvalidated(queryClient), [true, true]);
});

test("an unchanged reconnect snapshot keeps the original ping fallback", { timeout: 2000 }, async (t) => {
  const { state } = await mount(t);
  await act(async () => state().startPing());
  const stream = await reconnect(t);
  await act(async () => stream.push({ ...first }));

  await act(async () => t.mock.timers.tick(12_999));
  assert.equal(state().isPinging, true);
  await act(async () => t.mock.timers.tick(1));
  assert.equal(state().isPinging, false);
});

test("a terminal not-found reconnect cancels the active ping fallback", { timeout: 2000 }, async (t) => {
  const { state } = await mount(t);
  const setTimer = t.mock.method(globalThis, "setTimeout");
  const clearTimer = t.mock.method(globalThis, "clearTimeout");
  await act(async () => state().startPing());
  const fallback = setTimer.mock.calls.find(({ arguments: [, delay] }) => delay === 15_000);
  assert.ok(fallback);
  const stream = await reconnect(t);
  assert.equal(state().isPinging, true);

  await act(async () => stream.disconnect(Code.NotFound));
  assert.equal(state().isPinging, false);
  assert.ok(clearTimer.mock.calls.some(({ arguments: [timer] }) => timer === fallback.result));

  await act(async () => t.mock.timers.tick(15_000));
  assert.equal(streams.length, 2);
});

test("a changed reconnect snapshot invalidates related queries and completes the ping", { timeout: 2000 }, async (t) => {
  const { queryClient, state } = await mount(t);
  assert.deepEqual(relatedQueriesInvalidated(queryClient), [false, true]);
  await act(async () => state().startPing());
  const stream = await reconnect(t);
  const changed = { ...first, is_checked: true };
  await act(async () => stream.push(changed));
  assert.deepEqual(queryClient.getQueryData(serverKey(first)), changed);
  assert.equal(state().isPinging, false);
  assert.deepEqual(relatedQueriesInvalidated(queryClient), [true, true]);
});

test("a reconnect snapshot respects a pending server edit", { timeout: 2000 }, async (t) => {
  const { queryClient, state } = await mount(t);
  await act(async () => state().startPing());
  const stream = await reconnect(t);
  const pendingWrite = Promise.withResolvers();
  const mutation = queryClient.getMutationCache().build(queryClient, {
    mutationKey: serverUpdateKey(first.id),
    mutationFn: () => pendingWrite.promise,
  });
  const optimistic = { ...first, is_checked: true };
  queryClient.setQueryData(serverKey(first), optimistic);
  const write = mutation.execute();

  try {
    await act(async () => stream.push({ ...first }));
    assert.deepEqual(queryClient.getQueryData(serverKey(first)), optimistic);
    assert.equal(state().isPinging, true);
    assert.deepEqual(relatedQueriesInvalidated(queryClient), [false, true]);
  } finally {
    pendingWrite.resolve();
    await write;
  }
});
