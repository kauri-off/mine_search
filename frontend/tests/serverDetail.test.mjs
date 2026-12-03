import assert from "node:assert/strict";
import { existsSync, readFileSync } from "node:fs";
import { registerHooks } from "node:module";
import { test } from "node:test";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { Code, ConnectError } from "@connectrpc/connect";
import { JSDOM } from "jsdom";
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { MemoryRouter, Route, Routes, useNavigate } from "react-router-dom";
import { toast } from "sonner";
import ts from "typescript";
import { emptySummary, first, firstSummary, second, serverApi, streams, workerApi } from "./fixtures/serverStreamTransport.mjs";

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

async function mount(t, { initialSnapshot = true } = {}) {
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
      createElement(Route, { path: "/", element: createElement("h1", null, "Dashboard") }));
  }

  await act(async () => root.render(createElement(QueryClientProvider, { client: queryClient },
    createElement(LanguageProvider, null, createElement(MemoryRouter, { initialEntries: [`/server/${first.id}`] },
      createElement(TestRoutes))))));
  assert.equal(streams.length, 1);
  if (initialSnapshot) await act(async () => streams[0].push(first));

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

test("advanced ping dispatches immediately and refreshes the summary and an overlapping first roster", { timeout: 5000 }, async (t) => {
  const { AdvancedLoginOutcome, AdvancedWhitelistEvidence } = await import("../src/gen/api_pb.ts");
  const stale = Promise.withResolvers();
  const running = Promise.withResolvers();
  const workers = [
    { workerId: "legacy", name: "Legacy worker", online: true },
    { workerId: "offline", name: "Offline worker", online: false, supportsAdvancedChecks: true },
    { workerId: "capable", name: "Capable worker", online: true, supportsAdvancedChecks: true },
  ];
  t.mock.method(workerApi, "listWorkers", async () => workers);
  const player = { id: 8, server_id: first.id, name: "MineSearchKnown", status: "Regular", last_seen_at: first.updated };
  const observations = [
    { name: player.name, permissionLevel: 0, observedAt: first.updated },
    { name: "MineSearchFresh", observedAt: first.updated },
    { name: "OutOfRange", permissionLevel: 5, observedAt: first.updated },
  ];
  const fetchRoster = t.mock.method(serverApi, "fetchPlayerList", () => stale.promise);
  const fetchInfo = t.mock.method(serverApi, "fetchServerInfo");
  const fetchSummary = t.mock.method(serverApi, "fetchServerSummary");
  const ping = t.mock.method(serverApi, "pingServerAdvanced", () => running.promise);
  const { button, click, flushQueries, setLanguage } = await mount(t);
  await flushQueries();
  const buttons = [...document.querySelectorAll("button")];
  assert.ok(buttons.indexOf(button("Ping server")) < buttons.indexOf(button("Advanced Ping")));

  await click("Advanced Ping");
  assert.equal(button("Legacy worker"), undefined);
  assert.equal(button("Offline worker"), undefined);
  await click("Capable worker");
  await flushQueries();
  assert.deepEqual(ping.mock.calls.map(({ arguments: args }) => args), [[first.id, "capable"]]);
  assert.equal(button("Without connection"), undefined);
  assert.equal(button("Running advanced ping…")?.disabled, true);

  const readsBeforeCompletion = fetchRoster.mock.callCount();
  const summaryReadsBeforeCompletion = fetchSummary.mock.callCount();
  const [, staleSignal] = fetchRoster.mock.calls.at(-1).arguments;
  fetchRoster.mock.mockImplementation(async () => ({ players: [player], probeProfiles: observations }));
  fetchSummary.mock.mockImplementation(async () => ({
    ...firstSummary,
    advancedPing: {
      vanillaEntry: AdvancedLoginOutcome.ENTERED_PLAY,
      whitelistEvidence: AdvancedWhitelistEvidence.KNOWN_ENTERED_FRESH_REFUSED,
    },
  }));
  await act(async () => running.resolve());
  await flushQueries();
  assert.equal(staleSignal.aborted, true);
  assert.equal(fetchRoster.mock.callCount(), readsBeforeCompletion + 1);
  assert.equal(fetchInfo.mock.callCount(), 0);
  assert.equal(fetchSummary.mock.callCount(), summaryReadsBeforeCompletion + 1);
  await act(async () => stale.resolve({ players: [], probeProfiles: [] }));
  await flushQueries();

  assert.equal(summaryMetric("Vanilla client"), "Connected");
  assert.equal(summaryMetric("Whitelist"), "First profile entered, second refused");
  assert.match(summaryCard().querySelector("dd .bg-emerald-950\\/60").textContent, /Connected/);
  assert.match(summaryCard().querySelector("dd .bg-amber-950\\/60").textContent, /First profile entered, second refused/);
  const rows = [...document.querySelectorAll("tbody tr")];
  assert.equal(rows.length, 4);
  assert.match(rows[0].textContent, /MineSearchKnown/);
  assert.ok(rows[0].querySelector("fieldset"));
  assert.match(rows[1].textContent, /MineSearchKnown.*Test profile.*0 — All players/);
  assert.match(rows[1].querySelector(".bg-emerald-950\\/60").textContent, /0 — All players/);
  assert.equal(rows[1].querySelector("button").getAttribute("aria-label"), "Refresh permissions: MineSearchKnown");
  assert.match(rows[2].textContent, /MineSearchFresh.*Permission level unknown/);
  assert.match(rows[3].textContent, /Permission level unknown/);

  await setLanguage("ru");
  assert.ok(button("Пинговать"));
  assert.ok(button("Пинговать расширенно"));
  assert.equal(summaryMetric("Клиент без модов"), "Подключился");
  assert.equal(summaryMetric("Белый список"), "Первый профиль вошёл, второму отказано");
  assert.match(rows[1].textContent, /Тестовый профиль.*0 — Все игроки/);
});

test("address changes clear advanced evidence and the picker even when the displayed address returns", { timeout: 5000 }, async (t) => {
  const workers = [{ workerId: "capable", name: "Capable worker", online: true, supportsAdvancedChecks: true }];
  t.mock.method(workerApi, "listWorkers", async () => workers);
  const ping = t.mock.method(serverApi, "pingServerAdvanced", async () => {
    throw new ConnectError("synthetic disconnected worker", Code.Unavailable);
  });
  const errors = t.mock.method(toast, "error", () => {});
  const summary = t.mock.method(serverApi, "fetchServerSummary", async () => ({
    ...firstSummary, advancedPing: { vanillaEntry: 1, whitelistEvidence: 2 },
  }));
  const roster = t.mock.method(serverApi, "fetchPlayerList", async () => ({
    players: [], probeProfiles: [{ name: "MineSearchFresh", observedAt: first.updated }],
  }));
  const { button, click, flushQueries } = await mount(t);
  await flushQueries();
  assert.ok(summaryMetric("Whitelist"));
  assert.match(document.body.textContent, /MineSearchFresh/);
  await click("Advanced Ping");
  assert.ok(button("Capable worker"));
  const newSummary = Promise.withResolvers();
  const newRoster = Promise.withResolvers();
  summary.mock.mockImplementation(() => newSummary.promise);
  roster.mock.mockImplementation(() => newRoster.promise);
  await act(async () => streams[0].push({ ...first, address_revision: 2n }));
  await flushQueries();
  assert.equal(button("Capable worker"), undefined);
  assert.equal(ping.mock.callCount(), 0);
  assert.equal(summaryMetric("Whitelist"), undefined);
  assert.doesNotMatch(document.body.textContent, /MineSearchFresh/);
  await act(async () => {
    newSummary.resolve(firstSummary);
    newRoster.resolve({ players: [], probeProfiles: [] });
  });

  await click("Advanced Ping");
  await click("Capable worker");
  await flushQueries();
  assert.deepEqual(ping.mock.calls[0].arguments, [first.id, "capable"]);
  assert.deepEqual(errors.mock.calls.map(({ arguments: args }) => args), [["Advanced ping failed"]]);
  assert.equal(button("Advanced Ping")?.disabled, false);
});

test("an overlapping first player read is refreshed before a role editor unlocks", { timeout: 5000 }, async (t) => {
  const stale = Promise.withResolvers();
  const player = { id: 8, server_id: first.id, name: "PlayerEight", status: "Regular", last_seen_at: first.updated };
  let reads = 0;
  t.mock.method(serverApi, "fetchPlayerList", async () => ++reads === 1 ? stale.promise : { players: [{ ...player, status: "Admin" }], probeProfiles: [] });
  const { playerWriteKey, refreshPlayerQueries } = await import("../src/hooks/useServerStream.ts");
  const { button, queryClient, flushQueries } = await mount(t, { initialSnapshot: false });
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
  await act(async () => stale.resolve({ players: [player], probeProfiles: [] }));
  await flushQueries();
  assert.equal(button("Admin").getAttribute("aria-pressed"), "true");
  assert.equal(button("Regular").matches(":disabled"), false);
});

test("the server summary supports loading, retry, live updates and a route with no samples", { timeout: 5000 }, async (t) => {
  const pending = Promise.withResolvers();
  const fetchSummary = t.mock.method(serverApi, "fetchServerSummary", () => pending.promise);
  const { click, flushQueries, navigate, setLanguage } = await mount(t);
  assert.equal(summaryCard().querySelector("h2").textContent, "Server summary");
  assert.equal(summaryCard().querySelector('[role="status"]').getAttribute("aria-label"), "Loading");
  assert.deepEqual(fetchSummary.mock.calls.map(({ arguments: [id] }) => id), [first.id, first.id]);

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
  assert.deepEqual(fetchSummary.mock.calls.map(({ arguments: [id] }) => id), [first.id, first.id, first.id, first.id, second.id]);
});

test("successful player changes refresh the summary for the current server", { timeout: 5000 }, async (t) => {
  const player = { id: 42, server_id: first.id, name: "FixturePlayer", status: "None", last_seen_at: first.updated };
  t.mock.method(serverApi, "fetchPlayerList", async () => ({ players: [player], probeProfiles: [] }));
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
  const initialReads = fetchSummary.mock.callCount();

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
  assert.deepEqual(fetchSummary.mock.calls.slice(initialReads).map(({ arguments: [id] }) => id), [first.id, first.id]);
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

for (const mutation of ["updatePlayer", "deletePlayer"]) {
  test(`a failed ${mutation} cannot restore probe results after the address changes`, { timeout: 5000 }, async (t) => {
    const player = { id: 42, server_id: first.id, name: "FixturePlayer", status: "None", last_seen_at: first.updated };
    const pending = Promise.withResolvers();
    let roster = {
      players: [player],
      probeProfiles: [{ name: "MineSearchKnown", permissionLevel: 4, observedAt: first.updated }],
    };
    t.mock.method(serverApi, "fetchPlayerList", async () => roster);
    t.mock.method(serverApi, mutation, () => pending.promise);
    t.mock.method(toast, "error", () => {});
    const { click, flushQueries } = await mount(t);
    await flushQueries();
    assert.match(document.body.textContent, /4 — Owners/);

    if (mutation === "updatePlayer") {
      await click("Admin");
    } else {
      await click("Delete: FixturePlayer");
      await click("Yes");
    }

    roster = {
      players: [player],
      probeProfiles: [{ name: "MineSearchFresh", permissionLevel: 0, observedAt: first.updated }],
    };
    await act(async () => streams[0].push({ ...first, port: 25566, address_revision: 1n }));
    await flushQueries();
    assert.match(document.body.textContent, /0 — All players/);
    await act(async () => pending.reject(new Error("synthetic failed mutation")));
    await flushQueries();

    assert.doesNotMatch(document.body.textContent, /4 — Owners/);
    assert.match(document.body.textContent, /0 — All players/);
  });
}

test("an unchanged stream reconnect refreshes a probe completed while disconnected", { timeout: 5000 }, async (t) => {
  let summary = firstSummary;
  let probeProfiles = [];
  t.mock.method(serverApi, "fetchServerSummary", async () => summary);
  t.mock.method(serverApi, "fetchPlayerList", async () => ({ players: [], probeProfiles }));
  const { flushQueries } = await mount(t);
  await flushQueries();
  assert.equal(summaryMetric("Whitelist"), undefined);

  await act(async () => streams[0].disconnect());
  summary = { ...firstSummary, advancedPing: { vanillaEntry: 1, whitelistEvidence: 2 } };
  probeProfiles = [{ name: "MineSearchFresh", permissionLevel: 0, observedAt: first.updated }];
  await act(async () => t.mock.timers.tick(2000));
  assert.equal(streams.length, 2);
  await act(async () => streams[1].push(first));
  await flushQueries();

  assert.match(summaryMetric("Whitelist"), /Second test profile entered/i);
  assert.match(document.body.textContent, /0 — All players/);
});

test("server details show an explicit absence of loader signs and keep the mods flag in editing", { timeout: 5000 }, async (t) => {
  const { click, setLanguage, flushQueries } = await mount(t);
  await setLanguage("ru");
  await act(async () => streams[0].push({ ...first, loader_evidence: 0, requires_mods: true }));
  await flushQueries();
  const loader = [...document.querySelectorAll("dt")]
    .find(term => term.textContent === "Признаки загрузчика");
  assert.equal(loader?.nextElementSibling?.textContent, "Отсутствуют");
  assert.doesNotMatch(document.body.textContent, /Нужны моды/);
  await click("Изменить");
  assert.match(document.body.textContent, /Нужны моды/);
});

test("a probe update refreshes evidence while a normal ping is pending", { timeout: 5000 }, async (t) => {
  let summary = firstSummary;
  t.mock.method(serverApi, "fetchServerSummary", async () => summary);
  t.mock.method(serverApi, "pingServer", async () => {});
  const { button, sendPing, flushQueries } = await mount(t);
  await sendPing();
  summary = { ...firstSummary, advancedPing: { vanillaEntry: 1, whitelistEvidence: 2 } };
  await act(async () => streams[0].push({ ...first, advancedPingUpdate: true }));
  await flushQueries();
  assert.equal(summaryMetric("Whitelist"), "Second test profile entered");
  assert.equal(button("Pinging...")?.disabled, true);
  await act(async () => streams[0].push(first));
  assert.ok(button("Ping server"));
});

test("advanced ping completion preserves a pending server edit", { timeout: 5000 }, async (t) => {
  const running = Promise.withResolvers();
  const editing = Promise.withResolvers();
  let summary = firstSummary;
  t.mock.method(workerApi, "listWorkers", async () => [
    { workerId: "capable", name: "Capable worker", online: true, supportsAdvancedChecks: true },
  ]);
  t.mock.method(serverApi, "fetchServerSummary", async () => summary);
  t.mock.method(serverApi, "pingServerAdvanced", () => running.promise);
  t.mock.method(serverApi, "updateServer", () => editing.promise);
  const { click, flushQueries, queryClient } = await mount(t);
  await click("Advanced Ping");
  await click("Capable worker");
  await act(async () => [...document.querySelectorAll("button")]
    .find(button => /^Checked/.test(button.textContent)).click());
  await flushQueries();
  assert.equal(queryClient.getQueryData(["server", first.id]).is_checked, true);
  summary = { ...firstSummary, advancedPing: { vanillaEntry: 1, whitelistEvidence: 2 } };
  await act(async () => running.resolve());
  await flushQueries();
  assert.equal(summaryMetric("Whitelist"), "Second test profile entered");
  assert.equal(queryClient.getQueryData(["server", first.id]).is_checked, true);
  await act(async () => editing.resolve());
});

test("returning to a server reloads evidence cached before a probe", { timeout: 5000 }, async (t) => {
  let summary = firstSummary;
  let probeProfiles = [];
  t.mock.method(serverApi, "fetchServerSummary", async () => summary);
  t.mock.method(serverApi, "fetchPlayerList", async () => ({ players: [], probeProfiles }));
  const { navigate, flushQueries } = await mount(t);
  await flushQueries();
  assert.equal(summaryMetric("Whitelist"), undefined);
  await navigate(second.id);
  await act(async () => streams[1].push(second));
  await flushQueries();
  summary = { ...firstSummary, advancedPing: { vanillaEntry: 1, whitelistEvidence: 2 } };
  probeProfiles = [{ name: "MineSearchFresh", permissionLevel: 0, observedAt: first.updated }];
  await navigate(first.id);
  await act(async () => streams[2].push(first));
  await flushQueries();
  assert.equal(summaryMetric("Whitelist"), "Second test profile entered");
  assert.match(document.body.textContent, /0 — All players/);
});

test("the first server snapshot refreshes evidence after the initial reads", { timeout: 5000 }, async (t) => {
  let summary = firstSummary;
  let probeProfiles = [];
  t.mock.method(serverApi, "fetchServerSummary", async () => summary);
  t.mock.method(serverApi, "fetchPlayerList", async () => ({ players: [], probeProfiles }));
  const { flushQueries } = await mount(t, { initialSnapshot: false });
  await flushQueries();
  assert.equal(summaryMetric("Whitelist"), undefined);
  assert.doesNotMatch(document.body.textContent, /MineSearchFresh/);

  summary = { ...firstSummary, advancedPing: { vanillaEntry: 1, whitelistEvidence: 2 } };
  probeProfiles = [{ name: "MineSearchFresh", permissionLevel: 0, observedAt: first.updated }];
  await act(async () => streams[0].push(first));
  await flushQueries();

  assert.equal(summaryMetric("Whitelist"), "Second test profile entered");
  assert.match(document.body.textContent, /0 — All players/);
});

test("row and bulk permission refresh pass raw displayed names to a capable worker and miss silently", { timeout: 5000 }, async (t) => {
  const workerId = "permission-worker";
  t.mock.method(workerApi, "listWorkers", async () => [
    { workerId: "old", name: "Advanced only", online: true, supportsAdvancedChecks: true },
    { workerId: "offline", name: "Offline permissions", online: false, supportsPermissionRefresh: true },
    { workerId, name: "Permission worker", online: true, supportsAdvancedChecks: true, supportsPermissionRefresh: true },
  ]);
  const player = { id: 8, server_id: first.id, name: "Alex", status: "Regular", last_seen_at: first.updated };
  const roster = {
    players: [player, { ...player, id: 9, name: "MineSearchKnown" }],
    probeProfiles: [
      { name: "MineSearchKnown", observedAt: first.updated },
      { name: "MineSearchFresh", observedAt: first.updated },
    ],
  };
  const readRoster = t.mock.method(serverApi, "fetchPlayerList", async () => roster);
  const readSummary = t.mock.method(serverApi, "fetchServerSummary");
  const readHistory = t.mock.method(serverApi, "fetchServerSnapshots");
  const rpc = t.mock.method(serverApi, "refreshProbePermissions", async () => ({ attemptedProfiles: 0, observedProfiles: 0 }));
  const error = t.mock.method(toast, "error", () => {});
  const { button, click, flushQueries, setLanguage } = await mount(t);
  await flushQueries();
  const rosterReads = readRoster.mock.callCount();
  const summaryReads = readSummary.mock.callCount();
  const historyReads = readHistory.mock.callCount();

  await click("Refresh permissions: Alex");
  assert.ok(button("Permission worker"));
  assert.equal(button("Advanced only"), undefined);
  assert.equal(button("Offline permissions"), undefined);
  await click("Permission worker");
  await flushQueries();
  assert.deepEqual(rpc.mock.calls[0].arguments[0], { serverId: first.id, addressRevision: 0n, workerId, names: ["Alex"] });
  assert.equal(error.mock.callCount(), 0);
  assert.equal(readRoster.mock.callCount(), rosterReads);
  assert.equal(button("Refresh permissions: Alex").disabled, false);

  readRoster.mock.mockImplementation(async () => ({
    ...roster,
    probeProfiles: roster.probeProfiles.map((profile) => ({ ...profile, permissionLevel: 0 })),
  }));
  rpc.mock.mockImplementation(async () => ({ attemptedProfiles: 2, observedProfiles: 2 }));
  await click("Refresh permissions");
  await click("Permission worker");
  await flushQueries();
  assert.deepEqual(rpc.mock.calls[1].arguments[0].names, ["Alex", "MineSearchKnown", "MineSearchFresh"]);
  assert.equal(readRoster.mock.callCount(), rosterReads + 1);
  assert.equal(readSummary.mock.callCount(), summaryReads);
  assert.equal(readHistory.mock.callCount(), historyReads);
  const rows = [...document.querySelectorAll("tbody tr")];
  assert.doesNotMatch(rows[1].textContent, /0 — All players/);
  assert.match(rows[2].textContent, /0 — All players/);

  await act(async () => streams[0].push({ ...first, probePermissionsUpdate: true }));
  await flushQueries();
  assert.equal(readRoster.mock.callCount(), rosterReads + 2);
  assert.equal(readSummary.mock.callCount(), summaryReads);
  assert.equal(readHistory.mock.callCount(), historyReads);
  await setLanguage("ru");
  assert.ok(button("Обновить права: Alex"));
});

test("permission refresh tracks each requested row across overlapping mutations", { timeout: 5000 }, async (t) => {
  t.mock.method(workerApi, "listWorkers", async () => [
    { workerId: "first", name: "First worker", online: true, supportsPermissionRefresh: true },
    { workerId: "second", name: "Second worker", online: true, supportsPermissionRefresh: true },
  ]);
  t.mock.method(serverApi, "fetchPlayerList", async () => ({
    players: [],
    probeProfiles: ["MineSearchKnown", "MineSearchFresh"].map((name) => ({ name, observedAt: first.updated })),
  }));
  const known = Promise.withResolvers();
  const fresh = Promise.withResolvers();
  const rpc = t.mock.method(serverApi, "refreshProbePermissions", ({ workerId }) => workerId === "first" ? known.promise : fresh.promise);
  const errors = t.mock.method(toast, "error", () => {});
  const { button, click, flushQueries } = await mount(t);
  await flushQueries();
  await click("Refresh permissions: MineSearchKnown");
  await click("First worker");
  await flushQueries();
  assert.equal(button("Refresh permissions: MineSearchKnown").getAttribute("aria-busy"), "true");
  assert.equal(button("Refresh permissions: MineSearchFresh").disabled, false);
  assert.equal(button("Refresh permissions").disabled, true);

  await click("Refresh permissions: MineSearchFresh");
  await click("Second worker");
  await flushQueries();
  assert.deepEqual(rpc.mock.calls.map(({ arguments: [request] }) => [request.workerId, request.names]), [
    ["first", ["MineSearchKnown"]], ["second", ["MineSearchFresh"]],
  ]);
  await act(async () => fresh.reject(new ConnectError("synthetic disconnect", Code.Unavailable)));
  await flushQueries();
  assert.equal(button("Refresh permissions: MineSearchFresh").disabled, false);
  assert.equal(button("Refresh permissions: MineSearchKnown").disabled, true);
  assert.equal(button("Refresh permissions").disabled, true);
  assert.deepEqual(errors.mock.calls.map(({ arguments: args }) => args), [["Permission refresh failed"]]);
  await act(async () => known.resolve({ attemptedProfiles: 1, observedProfiles: 0 }));
  await flushQueries();
  assert.equal(button("Refresh permissions").disabled, false);
  assert.deepEqual(errors.mock.calls[1].arguments, ["Could not observe all requested permission levels"]);
});

test("permission refresh uses the displayed address revision and clears the old selection", { timeout: 5000 }, async (t) => {
  t.mock.method(workerApi, "listWorkers", async () => [
    { workerId: "worker", name: "Permission worker", online: true, supportsPermissionRefresh: true },
  ]);
  t.mock.method(serverApi, "fetchPlayerList", async () => ({
    players: [],
    probeProfiles: [{ name: "MineSearchKnown", observedAt: first.updated }],
  }));
  const old = Promise.withResolvers();
  const rpc = t.mock.method(serverApi, "refreshProbePermissions", (request) => request.addressRevision === 0n
    ? old.promise : Promise.resolve({ attemptedProfiles: 1, observedProfiles: 1 }));
  const errors = t.mock.method(toast, "error", () => {});
  const { button, click, flushQueries } = await mount(t);
  await flushQueries();
  const row = "Refresh permissions: MineSearchKnown";
  await click(row);
  await click("Permission worker");
  await flushQueries();
  assert.equal(button(row).disabled, true);

  await act(async () => streams[0].push({ ...first, address_revision: 1n }));
  await flushQueries();
  assert.equal(button(row).disabled, false);
  await click(row);
  assert.ok(button("Permission worker"));
  await act(async () => streams[0].push({ ...first, address_revision: 2n }));
  await flushQueries();
  assert.equal(button("Permission worker"), undefined);
  assert.equal(rpc.mock.callCount(), 1);

  await click(row);
  await click("Permission worker");
  await flushQueries();
  assert.deepEqual(rpc.mock.calls.map(({ arguments: [request] }) => request.addressRevision), [0n, 2n]);
  await act(async () => old.reject(new ConnectError("synthetic address revision change", Code.Aborted)));
  await flushQueries();
  assert.equal(errors.mock.callCount(), 0);
});
