import assert from "node:assert/strict";
import { existsSync, readFileSync } from "node:fs";
import { registerHooks } from "node:module";
import { test } from "node:test";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { Code } from "@connectrpc/connect";
import { JSDOM } from "jsdom";
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { MemoryRouter, Route, Routes, useNavigate } from "react-router-dom";
import { toast } from "sonner";
import ts from "typescript";
import { advancedApi, emptySummary, first, firstSummary, second, serverApi, streams, workerApi } from "./fixtures/serverStreamTransport.mjs";

const sourceRoot = new URL("../src/", import.meta.url);
const transport = new URL("./fixtures/serverStreamTransport.mjs", import.meta.url).href;
registerHooks({
  resolve(specifier, context, nextResolve) {
    if (specifier === "@/api/client") return { url: transport, shortCircuit: true };
    const source = specifier.startsWith("@/")
      ? new URL(specifier.slice(2), sourceRoot)
      : specifier.startsWith(".") && context.parentURL?.startsWith(sourceRoot.href)
        ? new URL(specifier, context.parentURL)
        : null;
    if (source) {
      for (const suffix of [".ts", ".tsx", "/index.ts", "/index.tsx"]) {
        const file = new URL(source.href + suffix);
        if (existsSync(file)) return { url: file.href, shortCircuit: true };
      }
    }
    return nextResolve(specifier, context);
  },
  load(url, context, nextLoad) {
    if (!url.startsWith(sourceRoot.href) || !/\.tsx?$/.test(url)) return nextLoad(url, context);
    const { outputText } = ts.transpileModule(readFileSync(new URL(url), "utf8"), {
      fileName: url,
      compilerOptions: { jsx: ts.JsxEmit.ReactJSX, module: ts.ModuleKind.ESNext, target: ts.ScriptTarget.ES2022 },
    });
    return { format: "module", source: outputText, shortCircuit: true };
  },
});

async function mount(t) {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  streams.length = 0;
  const dom = new JSDOM("<div id='root'></div>", { url: "http://localhost" });
  globalThis.window = dom.window;
  globalThis.document = dom.window.document;
  globalThis.localStorage = dom.window.localStorage;
  globalThis.HTMLElement = dom.window.HTMLElement;
  globalThis.IS_REACT_ACT_ENVIRONMENT = true;
  localStorage.setItem("lang", "en");
  const { ServerDetail } = await import("../src/pages/ServerDetail.tsx");
  const { AdvancedPlayers } = await import("../src/components/advanced/AdvancedPlayers.tsx");
  const { LanguageProvider, useTranslation } = await import("../src/i18n/index.ts");
  await import("../src/components/serverDetail/OnlineGraph.tsx");
  const queryClient = new QueryClient({ defaultOptions: { queries: { gcTime: Infinity, staleTime: Infinity, retry: false } } });
  const listKey = ["servers", "synthetic"];
  queryClient.setQueryData(listKey, { pages: [{ servers: [first, second], nextCursor: "synthetic-cursor" }], pageParams: [undefined] });
  queryClient.setQueryData(["workers"], await workerApi.listWorkers());
  const root = createRoot(document.getElementById("root"));

  t.after(async () => {
    await act(async () => root.unmount());
    queryClient.clear();
    delete globalThis.IS_REACT_ACT_ENVIRONMENT;
    delete globalThis.HTMLElement;
    delete globalThis.localStorage;
    delete globalThis.document;
    delete globalThis.window;
    dom.window.close();
  });

  let navigate;
  let setLang;
  function TestRoutes() {
    navigate = useNavigate();
    ({ setLang } = useTranslation());
    return createElement(Routes, null,
      createElement(Route, { path: "/server/:serverId", element: createElement(ServerDetail) }),
      createElement(Route, { path: "/advanced", element: createElement(AdvancedPlayers, { serverId: first.id }) }),
      createElement(Route, { path: "/", element: createElement("h1", null, "Dashboard") }));
  }

  await act(async () => root.render(createElement(QueryClientProvider, { client: queryClient },
    createElement(LanguageProvider, null, createElement(MemoryRouter, { initialEntries: [`/server/${first.id}`] },
      createElement(TestRoutes))))));
  assert.equal(streams.length, 1);
  await act(async () => streams[0].push(first));

  function button(label) {
    return [...document.querySelectorAll("button")].find((item) =>
      item.getAttribute("aria-label") === label || item.textContent.trim() === label);
  }

  async function click(label) {
    const target = button(label);
    assert.ok(target, `missing button: ${label}`);
    await act(async () => target.click());
  }

  async function sendPing() {
    await click("Ping server");
    await click("Test worker");
    await click("Without connection");
    assert.equal(button("Pinging...")?.disabled, true);
  }

  return {
    button,
    click,
    sendPing,
    queryClient,
    listKey,
    navigate: (id) => act(async () => navigate(`/server/${id}`)),
    openAdvanced: () => act(async () => navigate("/advanced")),
    setLanguage: (lang) => act(async () => setLang(lang)),
    flushQueries: () => act(async () => t.mock.timers.tick(1)),
  };
}

function summaryCard() {
  return document.querySelector("section[aria-labelledby]");
}

function summaryMetric(label) {
  const term = [...summaryCard().querySelectorAll("dt")].find((item) => item.textContent === label);
  return term?.nextElementSibling?.textContent;
}

test("a terminal stream overrides a cached server and only affects that route", { timeout: 5000 }, async (t) => {
  const { button, listKey, navigate, queryClient } = await mount(t);
  assert.ok(button("Ping server"));
  await act(async () => streams[0].disconnect(Code.NotFound));
  assert.match(document.body.textContent, /Server not found/);
  assert.equal(button("Ping server"), undefined);
  assert.equal(queryClient.getQueryState(listKey).isInvalidated, true);

  await navigate(second.id);
  await act(async () => streams[1].push(second));
  assert.doesNotMatch(document.body.textContent, /Server not found/);
  assert.ok(button("Ping server"));
});

test("server details show persisted membership and confirm enrollment before the queue reloads", { timeout: 5000 }, async (t) => {
  const queue = { entries: [{ serverId: first.id, canRun: false, checks: [] }], developmentPorts: [] };
  const reload = Promise.withResolvers();
  const list = t.mock.method(advancedApi, "list", async () => queue);
  const promote = t.mock.method(advancedApi, "promote", async () => ({}));
  const { button, click, navigate, flushQueries, setLanguage } = await mount(t);
  await flushQueries();
  assert.match(document.body.textContent, /In queue/);
  assert.equal(button("Add to Advanced · 192.0.2.1"), undefined);

  await navigate(second.id);
  await act(async () => streams[1].push(second));
  assert.doesNotMatch(document.body.textContent, /In queue/);
  list.mock.mockImplementation(() => reload.promise);
  await click("Add to Advanced · 192.0.2.1:25566");
  await flushQueries();
  assert.match(document.body.textContent, /In queue/);
  assert.equal(button("Add to Advanced · 192.0.2.1:25566"), undefined);
  assert.deepEqual(promote.mock.calls.map((call) => call.arguments[0]), [second.id]);
  await setLanguage("ru");
  assert.match(document.body.textContent, /В очереди/);
  await act(async () => reload.resolve({
    ...queue, entries: [...queue.entries, { serverId: second.id, canRun: true, checks: [] }],
  }));
  await flushQueries();
  assert.match(document.body.textContent, /В очереди/);
  assert.doesNotMatch(document.body.textContent, /Whitelist evidence|Observed permission|Fresh profile/);
});

test("server detail cannot overwrite a role while Advanced is saving it", { timeout: 5000 }, async (t) => {
  t.mock.method(serverApi, "fetchPlayerList", async () => ([{
    id: 8, server_id: first.id, name: "PlayerEight", status: "Regular", last_seen_at: first.updated,
  }]));
  const { playerWriteKey } = await import("../src/hooks/useServerStream.ts");
  const { button, queryClient, flushQueries } = await mount(t);
  const saving = Promise.withResolvers();
  const pendingWrite = queryClient.getMutationCache().build(queryClient, {
    mutationKey: playerWriteKey(first.id), mutationFn: () => saving.promise,
  });
  await act(async () => { void pendingWrite.execute(); });
  await flushQueries();
  assert.equal(button("Admin").matches(":disabled"), true);
  await act(async () => saving.resolve());
  await flushQueries();
  assert.equal(button("Admin").matches(":disabled"), false);
});

test("an overlapping first player read is refreshed before a role editor unlocks", { timeout: 5000 }, async (t) => {
  const stale = Promise.withResolvers();
  const player = { id: 8, server_id: first.id, name: "PlayerEight", status: "Regular", last_seen_at: first.updated };
  let reads = 0;
  t.mock.method(serverApi, "fetchPlayerList", async () => ++reads === 1 ? stale.promise : [{ ...player, status: "Admin" }]);
  const { playerWriteKey, refreshPlayerQueries } = await import("../src/hooks/useServerStream.ts");
  const { button, queryClient, flushQueries } = await mount(t);
  const saving = Promise.withResolvers();
  const pendingWrite = queryClient.getMutationCache().build(queryClient, {
    mutationKey: playerWriteKey(first.id),
    mutationFn: () => saving.promise,
    onSuccess: () => refreshPlayerQueries(queryClient, first.id),
  });
  await act(async () => { void pendingWrite.execute(); });
  await act(async () => saving.resolve());
  await flushQueries();
  assert.equal(reads, 2);
  await act(async () => stale.resolve([player]));
  await flushQueries();
  assert.equal(button("Admin").getAttribute("aria-pressed"), "true");
  assert.equal(button("Regular").matches(":disabled"), false);
});

test("reopening a roster shows the saved role while its reload is pending", { timeout: 5000 }, async (t) => {
  const player = { id: 8, server_id: first.id, name: "PlayerEight", status: "Regular", last_seen_at: first.updated };
  const reload = Promise.withResolvers();
  const saving = Promise.withResolvers();
  const fetchPlayers = t.mock.method(serverApi, "fetchPlayerList", async () => [player]);
  const update = t.mock.method(serverApi, "updatePlayer", () => saving.promise);
  t.mock.method(advancedApi, "listPlayers", async () => [{ player }]);
  const { button, click, flushQueries, navigate, openAdvanced } = await mount(t);
  await flushQueries();
  assert.equal(button("Regular").getAttribute("aria-pressed"), "true");

  await openAdvanced();
  await flushQueries();
  await click("Admin");
  fetchPlayers.mock.mockImplementation(() => reload.promise);
  await act(async () => saving.resolve());
  await flushQueries();

  await navigate(first.id);
  await flushQueries();
  assert.equal(fetchPlayers.mock.callCount(), 2);
  assert.equal(button("Admin").getAttribute("aria-pressed"), "true");
  await click("Regular");
  assert.deepEqual(update.mock.calls.map(({ arguments: [body] }) => body), [
    { id: player.id, status: "Admin" },
    { id: player.id, status: "Regular" },
  ]);
  await act(async () => reload.resolve([player]));
  await flushQueries();
});

test("reopening Advanced preserves a saved zero permission override until it is cleared", { timeout: 5000 }, async (t) => {
  const player = { id: 8, server_id: first.id, name: "PlayerEight", status: "Regular", last_seen_at: first.updated };
  const observed = { player, observedPermissionLevel: 2 };
  const saving = Promise.withResolvers();
  const reload = Promise.withResolvers();
  const listPlayers = t.mock.method(advancedApi, "listPlayers", async () => [observed]);
  const setPermission = t.mock.method(advancedApi, "setPermission", () => saving.promise);
  const { flushQueries, navigate, openAdvanced } = await mount(t);
  const selector = () => document.querySelector('select[aria-label="Manual permission · PlayerEight"]');
  const effective = () => selector().closest("tr").lastElementChild.textContent;
  const selectLevel = (value) => act(async () => {
    selector().value = value;
    selector().dispatchEvent(new window.Event("change", { bubbles: true }));
  });

  await openAdvanced();
  await flushQueries();
  assert.match(effective(), /^2 · /);
  await selectLevel("0");
  await navigate(first.id);
  listPlayers.mock.mockImplementation(() => reload.promise);
  await act(async () => saving.resolve());
  await flushQueries();

  await openAdvanced();
  await flushQueries();
  assert.equal(listPlayers.mock.callCount(), 2);
  assert.equal(selector().value, "0");
  assert.match(effective(), /^0 · /);
  assert.match(selector().closest("td").previousElementSibling.textContent, /^2 · /);

  await selectLevel("");
  await act(async () => reload.resolve([observed]));
  await flushQueries();
  assert.equal(selector().value, "");
  assert.match(effective(), /^2 · /);
  assert.deepEqual(setPermission.mock.calls.map(({ arguments: args }) => args), [
    [first.id, player.id, 0],
    [first.id, player.id, undefined],
  ]);
});

test("the server summary supports loading, retry, live updates and a route with no samples", { timeout: 5000 }, async (t) => {
  const pending = Promise.withResolvers();
  const fetchSummary = t.mock.method(serverApi, "fetchServerSummary", () => pending.promise);
  const { click, flushQueries, navigate, setLanguage } = await mount(t);
  assert.equal(summaryCard().querySelector("h2").textContent, "Server summary");
  assert.equal(summaryCard().querySelector('[role="status"]').getAttribute("aria-label"), "Loading");
  assert.deepEqual(fetchSummary.mock.calls.map(({ arguments: [id] }) => id), [first.id]);

  await act(async () => pending.reject(new Error("synthetic summary failure")));
  await flushQueries();
  assert.equal(summaryCard().querySelector('[role="alert"] p').textContent, "Failed to load the server summary");
  const stale = Promise.withResolvers();
  fetchSummary.mock.mockImplementation(() => stale.promise);
  await click("Retry");
  const [, staleSignal] = fetchSummary.mock.calls.at(-1).arguments;

  fetchSummary.mock.mockImplementation(async (id) => id === first.id ? firstSummary : emptySummary);
  await act(async () => streams[0].push({ ...first, online: 3 }));
  await flushQueries();
  assert.equal(staleSignal.aborted, true);
  await act(async () => stale.resolve({ ...firstSummary, knownPlayers: 0n }));
  await flushQueries();
  assert.equal(summaryCard().querySelector('[role="alert"]'), null);
  assert.equal(summaryMetric("Known players"), "1,234");
  assert.equal(summaryMetric("Average online"), "1.5");
  assert.equal(summaryMetric("Peak online"), "3");
  assert.equal(summaryMetric("Recorded samples"), "2");
  const firstSample = summaryMetric("First sample");
  const lastSample = summaryMetric("Latest sample");
  assert.ok(firstSample && lastSample);
  assert.notEqual(firstSample, lastSample);

  await setLanguage("ru");
  assert.equal(summaryCard().querySelector("h2").textContent, "Сводка по серверу");
  assert.equal(summaryMetric("Средний онлайн"), "1,5");
  await setLanguage("en");
  await navigate(second.id);
  await flushQueries();
  assert.match(summaryCard().textContent, /No history recorded yet/);
  assert.equal(summaryMetric("Known players"), "0");
  assert.ok(summaryMetric("First seen"));
  assert.equal(summaryMetric("Peak online"), undefined);
  assert.deepEqual(fetchSummary.mock.calls.map(({ arguments: [id] }) => id), [first.id, first.id, first.id, second.id]);
});

test("successful player changes refresh the summary for the current server", { timeout: 5000 }, async (t) => {
  const player = { id: 42, server_id: first.id, name: "FixturePlayer", status: "None", last_seen_at: first.updated };
  t.mock.method(serverApi, "fetchPlayerList", async () => [player]);
  let current = { ...firstSummary, knownPlayers: 1n, adminPlayers: 0n };
  const fetchSummary = t.mock.method(serverApi, "fetchServerSummary", async () => current);
  const update = t.mock.method(serverApi, "updatePlayer", async () => {
    current = { ...current, adminPlayers: 1n };
  });
  const remove = t.mock.method(serverApi, "deletePlayer", async () => {
    current = { ...current, knownPlayers: 0n, adminPlayers: 0n };
  });
  const { click, flushQueries } = await mount(t);
  await flushQueries();
  assert.equal(summaryMetric("Admins"), "0");

  await click("Admin");
  await flushQueries();
  assert.deepEqual(update.mock.calls[0].arguments, [{ id: player.id, status: "Admin" }]);
  assert.equal(summaryMetric("Admins"), "1");

  const deleteButton = document.querySelector('[aria-label="Delete: FixturePlayer"]');
  assert.ok(deleteButton);
  await act(async () => deleteButton.click());
  await click("Yes");
  await flushQueries();
  assert.deepEqual(remove.mock.calls[0].arguments, [{ id: player.id }]);
  assert.equal(summaryMetric("Known players"), "0");
  assert.equal(summaryMetric("Admins"), "0");
  assert.deepEqual(fetchSummary.mock.calls.map(({ arguments: [id] }) => id), [first.id, first.id, first.id]);
});

test("an older ping failure cannot end a newer ping after the fallback expires", { timeout: 5000 }, async (t) => {
  const { button, sendPing } = await mount(t);
  const oldPing = Promise.withResolvers();
  const newPing = Promise.withResolvers();
  const ping = t.mock.method(serverApi, "pingServer", () => oldPing.promise);
  const toastError = t.mock.method(toast, "error", () => {});

  await sendPing();
  await act(async () => t.mock.timers.tick(15_000));
  ping.mock.mockImplementation(() => newPing.promise);
  await sendPing();
  assert.equal(ping.mock.callCount(), 2);

  await act(async () => oldPing.reject(new Error("synthetic stale ping failure")));
  assert.equal(button("Pinging...")?.disabled, true);
  assert.equal(toastError.mock.callCount(), 0);

  await act(async () => newPing.reject(new Error("synthetic current ping failure")));
  assert.equal(button("Ping server")?.disabled, false);
  assert.equal(toastError.mock.callCount(), 1);
});

test("changing IP cancels the previous fallback and ignores failures from its pending ping", { timeout: 5000 }, async (t) => {
  const { button, navigate, sendPing } = await mount(t);
  const oldPing = Promise.withResolvers();
  const newPing = Promise.withResolvers();
  const ping = t.mock.method(serverApi, "pingServer", () => oldPing.promise);
  const toastError = t.mock.method(toast, "error", () => {});
  const setTimer = t.mock.method(globalThis, "setTimeout");
  const clearTimer = t.mock.method(globalThis, "clearTimeout");

  await sendPing();
  const fallback = setTimer.mock.calls.find(({ arguments: [, delay] }) => delay === 15_000);
  assert.ok(fallback);
  await navigate(second.id);
  assert.equal(streams[0].signal.aborted, true);
  assert.equal(streams[1].serverId, second.id);
  assert.equal(button("Ping server")?.disabled, false);
  assert.ok(clearTimer.mock.calls.some(({ arguments: [timer] }) => timer === fallback.result));

  ping.mock.mockImplementation(() => newPing.promise);
  await sendPing();
  assert.deepEqual(ping.mock.calls.map(({ arguments: [body] }) => body.server_id), [first.id, second.id]);
  await act(async () => oldPing.reject(new Error("synthetic old route ping failure")));
  assert.equal(button("Pinging...")?.disabled, true);
  assert.equal(toastError.mock.callCount(), 0);
  await act(async () => newPing.resolve());
});

test("a completed delete from a previous route leaves the current stream and ping active", { timeout: 5000 }, async (t) => {
  const { button, click, listKey, navigate, queryClient, sendPing } = await mount(t);
  const deletion = Promise.withResolvers();
  const del = t.mock.method(serverApi, "deleteServer", () => deletion.promise);
  const ping = Promise.withResolvers();
  t.mock.method(serverApi, "pingServer", () => ping.promise);

  await click("Delete server");
  await click("Delete");
  assert.deepEqual(del.mock.calls[0].arguments, [{ id: first.id }]);
  assert.deepEqual(queryClient.getQueryData(["serverSummary", first.id]), firstSummary);
  await navigate(second.id);
  await sendPing();

  await act(async () => deletion.resolve());
  assert.deepEqual(queryClient.getQueryData(listKey).pages, [{ servers: [second], nextCursor: "synthetic-cursor" }]);
  assert.equal(queryClient.getQueryData(["serverSummary", first.id]), undefined);
  assert.deepEqual(queryClient.getQueryData(["serverSummary", second.id]), emptySummary);
  assert.equal(streams[1].signal.aborted, false);
  assert.equal(document.querySelector("h1")?.textContent, `${second.ip}:${second.port}`);
  assert.equal(button("Pinging...")?.disabled, true);
  await act(async () => ping.resolve());
});
