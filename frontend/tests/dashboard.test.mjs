import assert from "node:assert/strict";
import { once } from "node:events";
import { existsSync, readFileSync } from "node:fs";
import { registerHooks } from "node:module";
import { test } from "node:test";
import { Code, ConnectError } from "@connectrpc/connect";
import { notifyManager, onlineManager, QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { JSDOM } from "jsdom";
import { act, createElement, StrictMode } from "react";
import { BrowserRouter, Route, Routes, useNavigate } from "react-router-dom";
import { toast } from "sonner";
import ts from "typescript";

const sourceRoot = new URL("../src/", import.meta.url);
registerHooks({
  resolve(specifier, context, nextResolve) {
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

const page = (first, length = 1) => Array.from({ length }, (_, index) => {
  const id = first - index;
  return {
    id,
    ip: `server-${id}.example.test`,
    port: 25565,
    online: 0,
    max: 10,
    versionName: "1.21",
    updated: "2026-01-01T00:00:00Z",
    descriptionHtml: "Synthetic server",
    wasOnline: true,
  };
});

async function mount(t, path, storedFilters, withShell = false) {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  notifyManager.setScheduler(queueMicrotask);
  const dom = new JSDOM("<div id='root'></div>", { url: `http://localhost${path}` });
  const { window } = dom;
  const { document, HTMLElement, localStorage } = window;
  const globals = {
    window, document, HTMLElement, localStorage, IS_REACT_ACT_ENVIRONMENT: true,
    Element: window.Element, Node: window.Node, MutationObserver: window.MutationObserver,
    getComputedStyle: window.getComputedStyle.bind(window),
    requestAnimationFrame: (fn) => setTimeout(fn, 16), cancelAnimationFrame: clearTimeout,
  };
  Object.assign(globalThis, globals);
  localStorage.setItem("lang", "en");
  if (storedFilters) localStorage.setItem("dashboard_filters", JSON.stringify(storedFilters));
  window.matchMedia = () => ({ matches: false, addEventListener() {}, removeEventListener() {} });
  Object.defineProperties(HTMLElement.prototype, {
    clientWidth: { get: () => 640 },
    clientHeight: { get: () => 392 },
    offsetWidth: { get: () => 640 },
    offsetHeight: { get() { return this.hasAttribute("data-index") ? 196 : 392; } },
  });
  HTMLElement.prototype.scrollTo = function ({ top }) { this.scrollTop = top; };

  const { createRoot } = await import("react-dom/client");
  const { Dashboard } = await import("../src/pages/Dashboard.tsx");
  const { Advanced } = await import("../src/pages/Advanced.tsx");
  const { AppShell } = await import("../src/components/AppShell.tsx");
  const { LanguageProvider } = await import("../src/i18n/index.ts");
  const { client } = await import("../src/api/client.ts");
  const { JoinStatus, ServerSort } = await import("../src/gen/api_pb.ts");
  t.mock.method(globalThis, "fetch", () => assert.fail("unexpected network request"));
  const requests = [];
  t.mock.method(client, "listServers", (request) => {
    const response = Promise.withResolvers();
    requests.push({ ...response, request });
    return response.promise;
  });
  const listAdvanced = t.mock.method(client, "listAdvanced", async () => ({ entries: [], developmentPorts: [] }));
  const queryClient = new QueryClient({ defaultOptions: { queries: { gcTime: Infinity, retry: false } } });
  const root = createRoot(document.getElementById("root"));
  t.after(async () => {
    await act(async () => root.unmount());
    queryClient.clear();
    notifyManager.setScheduler((callback) => setTimeout(callback, 0));
    window.close();
    for (const name of Object.keys(globals)) delete globalThis[name];
  });

  let navigate;
  function TestRoutes() {
    navigate = useNavigate();
    const routes = createElement(Routes, null,
      createElement(Route, { path: "/", element: createElement(Dashboard) }),
      createElement(Route, { path: "/advanced", element: createElement(Advanced) }),
      createElement(Route, { path: "/server/:serverId", element: createElement("h1", null, "Server detail") }));
    return withShell ? createElement(AppShell, null, routes) : routes;
  }
  await act(async () => root.render(createElement(StrictMode, null,
    createElement(QueryClientProvider, { client: queryClient }, createElement(LanguageProvider, null,
      createElement(BrowserRouter, null, createElement(TestRoutes)))))));

  const search = () => document.querySelector("input[type=search]");
  const sort = () => document.querySelector('select[aria-label="Sort servers"]');
  const cards = () => [...document.querySelectorAll("h3 a")];
  const loaded = () => [...document.querySelectorAll("p")].find((item) => item.textContent.startsWith("Loaded: "))?.textContent;
  const grid = () => document.querySelector("[data-index]").parentElement.parentElement;
  const button = (label) => [...document.querySelectorAll("button")].find((item) =>
    item.getAttribute("aria-label") === label || item.textContent.trim() === label);
  const radio = (label, value) => [...document.querySelectorAll("[role=radiogroup]")]
    .find((group) => document.getElementById(group.getAttribute("aria-labelledby")).textContent === label)
    .querySelectorAll("button")[value === null ? 0 : value ? 1 : 2];

  const copied = [];
  document.execCommand = (command) => {
    assert.equal(command, "copy");
    copied.push(document.querySelector("textarea[readonly]").value);
    return true;
  };
  const selectValue = (select, value) => act(async () => {
    select.value = value;
    select.dispatchEvent(new window.Event("change", { bubbles: true }));
  });
  return {
    window, document, localStorage, requests, search, sort, cards, loaded, button, radio, JoinStatus, ServerSort, copied, client,
    listAdvanced,
    selectValue,
    request: (index) => requests[index]?.request,
    params: () => new URLSearchParams(window.location.search),
    reply: (index, servers, nextCursor) => act(async () => {
      assert.ok(requests[index], `missing ListServers request ${index + 1}`);
      requests[index].resolve({ servers, nextCursor });
    }),
    fail: (index) => act(async () => requests[index].reject(new Error("synthetic list failure"))),
    type: (value) => act(async () => {
      const input = search();
      Object.getOwnPropertyDescriptor(window.HTMLInputElement.prototype, "value").set.call(input, value);
      input.dispatchEvent(new window.Event("input", { bubbles: true }));
    }),
    selectJoin: (value) => selectValue(document.querySelector("select[id]"), value),
    selectSort: (value) => selectValue(sort(), value),
    scroll: (offset) => act(async () => {
      const element = grid();
      element.scrollTop = offset;
      element.dispatchEvent(new window.Event("scroll"));
    }),
    go: (to) => act(async () => navigate(to)),
    back: (advanceBeforeRender = 0) => act(async () => {
      const navigated = once(window, "popstate");
      window.history.back();
      await navigated;
      t.mock.timers.tick(advanceBeforeRender);
    }),
    tick: (ms) => act(async () => t.mock.timers.tick(ms)),
  };
}

test("the copied filter URL restores the controls and catalogue around a detail visit", { timeout: 5000 }, async (t) => {
  const ui = await mount(t, "/?online=1");
  const query = "Café + 1.21 & more";
  assert.equal(ui.request(0).online, true);
  await ui.type(`  ${query}  `);
  assert.equal(ui.search().value, `  ${query}  `);
  await act(async () => ui.radio("Mods Required", false).click());
  await ui.selectJoin("Spoofable");
  assert.equal(ui.request(2).requiresMods, false);
  assert.equal(ui.request(2).joinStatus, ui.JoinStatus.SPOOFABLE);
  await ui.tick(399);
  assert.equal(ui.params().has("q"), false);
  await ui.tick(1);
  const filtered = ui.request(3);
  assert.deepEqual(filtered, {
    limit: 50n, sort: ui.ServerSort.NEWEST, cursor: undefined, licensed: undefined, checked: undefined,
    joinStatus: ui.JoinStatus.SPOOFABLE, crashed: undefined, hasPlayers: undefined,
    online: true, requiresMods: false, hasNonePlayers: undefined, query,
  });
  await ui.reply(3, page(7));
  assert.equal(ui.cards()[0].textContent, page(7)[0].ip);

  await act(async () => ui.button("Copy link to these filters").click());
  const link = new URL(ui.copied[0]);
  assert.deepEqual(Object.fromEntries(link.searchParams), { q: query, online: "1", mods: "0", join: "Spoofable" });
  await ui.type("unsaved detail draft");
  await act(async () => ui.cards()[0].click());
  await ui.tick(400);
  assert.equal(ui.document.querySelector("h1").textContent, "Server detail");
  await ui.back();
  assert.equal(ui.window.location.href, link.href);
  assert.equal(ui.search().value, query);
  assert.equal(ui.radio("Mods Required", false).getAttribute("aria-checked"), "true");
  assert.equal(ui.document.querySelector("select").value, "Spoofable");
  assert.equal(ui.cards()[0].textContent, page(7)[0].ip);
  assert.deepEqual(ui.request(4), filtered);
  await ui.reply(4, page(7));

  ui.localStorage.setItem("dashboard_filters", JSON.stringify({ online: false, query: "saved" }));
  await ui.go("/?q=different");
  assert.equal(ui.search().value, "different");
  await ui.go(link.pathname + link.search);
  assert.deepEqual(ui.request(6), filtered);
  assert.equal(ui.search().value, query);
});

test("going back between filtered URLs discards an uncommitted search even when their queries match", { timeout: 5000 }, async (t) => {
  const ui = await mount(t, "/?q=shared&online=1");
  await ui.reply(0, page(10));
  await ui.go("/?q=shared&online=0");
  await ui.reply(1, page(20));
  await ui.type("abandoned draft");
  assert.equal(ui.search().value, "abandoned draft");
  await ui.tick(397);
  await ui.back(1);
  assert.equal(ui.params().get("online"), "1");
  assert.equal(ui.params().get("q"), "shared");
  assert.equal(ui.search().value, "shared");
  assert.equal(ui.requests.some(({ request }) => request.query === "abandoned draft"), false);
  assert.equal(ui.localStorage.getItem("dashboard_filters"), null);
});

test("the default sort uses the server cursor and an empty final page ends the list", { timeout: 5000 }, async (t) => {
  const ui = await mount(t, "/?online=1");
  assert.equal(ui.request(0).cursor, undefined);
  await ui.reply(0, page(100, 50), "opaque:newest/+51");
  assert.equal(ui.requests.length, 1);
  assert.doesNotMatch(ui.document.body.textContent, /End of list/);
  await ui.scroll(48 * 196);
  assert.deepEqual(ui.request(1), { ...ui.request(0), cursor: "opaque:newest/+51" });
  await ui.scroll(47 * 196);
  await ui.scroll(48 * 196);
  assert.equal(ui.requests.length, 2);
  await ui.reply(1, []);
  assert.equal(ui.loaded(), "Loaded: 50");
  assert.match(ui.document.body.textContent, /End of list/);
  await ui.scroll(49 * 196);
  assert.equal(ui.requests.length, 2);
});

test("scrolling after returning to the catalogue waits for its refresh before paging", { timeout: 5000 }, async (t) => {
  const ui = await mount(t, "/?q=refresh&online=1");
  await ui.reply(0, page(100, 50), "opaque-before-refresh");
  assert.equal(ui.requests.length, 1);
  await act(async () => ui.cards()[0].click());
  await ui.back();
  assert.deepEqual(ui.request(1), ui.request(0));

  await ui.scroll(48 * 196);
  assert.equal(ui.requests.length, 2);
  await ui.reply(1, page(101, 50), "opaque-after-refresh");
  assert.deepEqual(ui.request(2), { ...ui.request(0), cursor: "opaque-after-refresh" });
  await ui.reply(2, page(51));
  assert.equal(ui.loaded(), "Loaded: 51");
  assert.match(ui.document.body.textContent, /End of list/);
});

for (const action of ["change", "reset"]) {
  test(`a pending continuation remains isolated after a filter ${action}`, { timeout: 5000 }, async (t) => {
    const ui = await mount(t, "/?q=old&online=1", { online: true });
    await ui.reply(0, page(100, 50), "opaque-filtered");
    await ui.scroll(48 * 196);
    assert.equal(ui.request(1).cursor, "opaque-filtered");

    if (action === "change") {
      await act(async () => ui.radio("Online", false).click());
      assert.equal(ui.request(2).query, "old");
      assert.equal(ui.request(2).online, false);
    } else {
      await ui.type("pending reset draft");
      await act(async () => ui.button("Reset filters").click());
      assert.equal(ui.window.location.search, "");
      assert.equal(ui.search().value, "");
      assert.equal(ui.localStorage.getItem("dashboard_filters"), null);
      assert.equal(ui.request(2).query, undefined);
      assert.equal(ui.request(2).online, undefined);
    }
    assert.equal(ui.request(2).cursor, undefined);
    assert.equal(ui.loaded(), "Loaded: 50");

    if (action === "change") {
      const previousCards = ui.cards().map((card) => card.textContent);
      await ui.reply(1, page(50, 50));
      assert.equal(ui.loaded(), "Loaded: 50");
      assert.deepEqual(ui.cards().map((card) => card.textContent), previousCards);
    }
    const pendingCatalogue = ui.document.body.textContent;
    await ui.reply(2, page(150));
    if (action === "reset") await ui.reply(1, page(50, 50));
    await ui.tick(400);
    assert.equal(ui.requests.length, 3);
    assert.deepEqual(ui.cards().map((card) => card.textContent), [page(150)[0].ip]);
    assert.equal(ui.loaded(), "Loaded: 1");
    assert.match(ui.document.body.textContent, /End of list/);
    assert.doesNotMatch(pendingCatalogue, /End of list/);
  });
}

test("a failed save warns while the shared URL and catalogue use the new filter", { timeout: 5000 }, async (t) => {
  const stored = JSON.stringify({ query: "saved", online: true });
  const ui = await mount(t, "/?q=shared&online=1&sort=ping", JSON.parse(stored), true);
  const write = t.mock.method(ui.window.Storage.prototype, "setItem", () => {
    throw new ui.window.DOMException("Storage is full", "QuotaExceededError");
  });

  await ui.type("new search");
  await ui.tick(400);
  assert.match(ui.document.querySelector('[role="alert"]')?.textContent ?? "", /Could not save filters/);
  assert.equal(ui.request(1).query, "new search");
  assert.equal(ui.request(1).sort, ui.ServerSort.PING_ASC);
  assert.equal(ui.search().value, "new search");
  assert.equal(ui.localStorage.getItem("dashboard_filters"), stored);
  await act(async () => ui.button("Copy link to these filters").click());
  assert.equal(new URL(ui.copied[0]).search, "?q=new+search&online=1&sort=ping");
  await act(async () => ui.document.querySelector('nav a[aria-current="page"]').click());
  assert.equal(ui.window.location.search, "?q=new+search&online=1&sort=ping");
  assert.match(ui.document.querySelector('[role="alert"]')?.textContent ?? "", /Could not save filters/);

  await ui.selectSort("updated");
  assert.equal(ui.request(2).sort, ui.ServerSort.RECENTLY_UPDATED);
  assert.match(ui.document.querySelector('[role="alert"]')?.textContent ?? "", /Could not save filters/);

  write.mock.restore();
  await act(async () => ui.radio("Online", false).click());
  assert.equal(ui.document.querySelector('[role="alert"]'), null);
  assert.equal(ui.request(3).online, false);
  assert.equal(JSON.parse(ui.localStorage.getItem("dashboard_filters")).query, "new search");
});

test("a failed reset keeps default filters in the current history entry and can be retried", { timeout: 5000 }, async (t) => {
  const stored = JSON.stringify({ query: "saved", online: true });
  const ui = await mount(t, "/?q=shared&online=0", JSON.parse(stored), true);
  const remove = t.mock.method(ui.window.Storage.prototype, "removeItem", () => {
    throw new ui.window.DOMException("Storage is blocked", "SecurityError");
  });

  await ui.type("pending reset draft");
  await act(async () => ui.button("Reset filters").click());
  await ui.tick(400);
  assert.equal(ui.window.location.search, "");
  assert.equal(ui.search().value, "");
  assert.equal(ui.radio("Online", null).getAttribute("aria-checked"), "true");
  assert.equal(ui.request(1).query, undefined);
  assert.equal(ui.request(1).online, undefined);
  assert.equal(ui.localStorage.getItem("dashboard_filters"), stored);
  assert.match(ui.document.querySelector('[role="alert"]')?.textContent ?? "", /Previously saved filters may reappear/);

  await act(async () => ui.document.querySelector('nav a[href="/"]').click());
  assert.equal(ui.window.location.search, "");
  assert.equal(ui.search().value, "");
  assert.match(ui.document.querySelector('[role="alert"]')?.textContent ?? "", /Could not clear saved filters/);

  await ui.go("/server/1");
  await ui.back();
  assert.equal(ui.window.location.search, "");
  assert.equal(ui.search().value, "");
  assert.match(ui.document.querySelector('[role="alert"]')?.textContent ?? "", /Could not clear saved filters/);

  await ui.go("/");
  assert.equal(ui.search().value, "saved");
  await ui.back();
  assert.equal(ui.search().value, "");

  remove.mock.restore();
  await act(async () => ui.button("Reset filters").click());
  assert.equal(ui.document.querySelector('[role="alert"]'), null);
  assert.equal(ui.localStorage.getItem("dashboard_filters"), null);
});

test("a failed save when removing the last filter does not restore stale saved filters", { timeout: 5000 }, async (t) => {
  const ui = await mount(t, "/?online=1", { online: true });
  t.mock.method(ui.window.Storage.prototype, "setItem", () => {
    throw new ui.window.DOMException("Storage is blocked", "SecurityError");
  });

  await act(async () => ui.radio("Online", null).click());
  assert.equal(ui.window.location.search, "");
  assert.equal(ui.radio("Online", null).getAttribute("aria-checked"), "true");
  assert.equal(ui.request(1).online, undefined);
  assert.match(ui.document.querySelector('[role="alert"]')?.textContent ?? "", /Could not save filters/);
});

test("selecting a sort shares it with the filters and retries opaque continuations until the search changes", { timeout: 5000 }, async (t) => {
  const ui = await mount(t, "/?q=old&mods=0");
  await ui.reply(0, page(100));
  await ui.selectSort("players");
  assert.deepEqual(Object.fromEntries(ui.params()), { q: "old", mods: "0", sort: "players" });
  assert.deepEqual(ui.request(1), { ...ui.request(0), sort: ui.ServerSort.PLAYERS_DESC });
  const cursor = "opaque:players/+100==";
  await ui.reply(1, page(200, 40), cursor);
  await ui.scroll(38 * 196);
  assert.deepEqual(ui.request(2), { ...ui.request(1), cursor });

  const activeCards = ui.cards().map((card) => card.textContent);
  await ui.fail(2);
  assert.equal(ui.loaded(), "Loaded: 40");
  assert.deepEqual(ui.cards().map((card) => card.textContent), activeCards);
  assert.match(ui.document.querySelector('[role="alert"]').textContent, /Failed to load more/);
  await act(async () => ui.button("Retry").click());
  assert.deepEqual(ui.request(3), ui.request(2));

  await ui.type("new search");
  assert.equal(ui.button("Export CSV").disabled, true);
  await ui.tick(400);
  assert.deepEqual(ui.request(4), { ...ui.request(1), query: "new search" });
  await ui.reply(3, page(150, 40), "previous-search");
  await ui.reply(4, page(300, 50));
  await ui.scroll(48 * 196);
  assert.equal(ui.requests.length, 5);
  assert.equal(ui.loaded(), "Loaded: 50");
  assert.match(ui.document.body.textContent, /End of list/);
});

test("a sort-only link uses its own filters and can be copied", { timeout: 5000 }, async (t) => {
  const ui = await mount(t, "/?sort=ping", { query: "local search", online: true });
  assert.equal(ui.sort().value, "ping");
  assert.equal(ui.request(0).sort, ui.ServerSort.PING_ASC);
  assert.equal(ui.request(0).query, undefined);
  assert.equal(ui.request(0).online, undefined);
  await act(async () => ui.button("Copy link to these filters").click());
  assert.equal(new URL(ui.copied[0]).search, "?sort=ping");
  await ui.selectSort("newest");
  assert.equal(ui.request(1).sort, ui.ServerSort.NEWEST);
  assert.equal(ui.request(1).query, undefined);
});

test("CSV export uses the applied filters and downloads the complete stream", { timeout: 5000 }, async (t) => {
  const query = "Café + 1.21 & more";
  const params = new URLSearchParams({ q: query, online: "1", licensed: "0", checked: "1", crashed: "0", mods: "0", players: "1", unclassified: "0", join: "Undetermined", sort: "updated" });
  const ui = await mount(t, `/?${params}`);
  assert.equal(ui.request(0).sort, ui.ServerSort.RECENTLY_UPDATED);
  const rows = Promise.withResolvers();
  const exportServers = t.mock.method(ui.client, "exportServers", async function* () {
    yield { csv: "id,motd\n" };
    await rows.promise;
    yield { csv: '2,"Café, test"\n' };
    yield { csv: "1,Example\n" };
  });
  const makeUrl = t.mock.method(URL, "createObjectURL", () => "blob:synthetic-csv");
  const revokeUrl = t.mock.method(URL, "revokeObjectURL", () => {});
  const downloads = [];
  t.mock.method(ui.window.HTMLAnchorElement.prototype, "click", function () {
    downloads.push({ href: this.href, file: this.download });
  });

  await act(async () => ui.button("Export CSV").click());
  assert.equal(ui.button("Exporting CSV…").disabled, true);
  assert.equal(exportServers.mock.callCount(), 1);
  const [request, { signal }] = exportServers.mock.calls[0].arguments;
  assert.deepEqual(request, { filters: {
    licensed: false, checked: true, joinStatus: ui.JoinStatus.UNDETERMINED, crashed: false,
    hasPlayers: true, online: true, requiresMods: false, hasNonePlayers: false, query,
  } });
  assert.equal(signal.aborted, false);
  assert.equal(makeUrl.mock.callCount(), 0);

  await act(async () => rows.resolve());
  const [blob] = makeUrl.mock.calls[0].arguments;
  assert.equal(blob.type, "text/csv;charset=utf-8");
  assert.equal(await blob.text(), 'id,motd\n2,"Café, test"\n1,Example\n');
  assert.deepEqual(downloads, [{ href: "blob:synthetic-csv", file: "minesearch-servers.csv" }]);
  assert.equal(ui.button("Export CSV").disabled, false);
  await ui.tick(1);
  assert.deepEqual(revokeUrl.mock.calls[0].arguments, ["blob:synthetic-csv"]);
});

test("failed and disposed exports do not download partial CSVs", { timeout: 5000 }, async (t) => {
  const ui = await mount(t, "/?online=1");
  const pending = [];
  t.mock.method(ui.client, "exportServers", async function* (_request, { signal }) {
    const stream = Promise.withResolvers();
    pending.push({ ...stream, signal });
    signal.addEventListener("abort", () => stream.reject(signal.reason), { once: true });
    yield { csv: "id,motd\n" };
    await stream.promise;
  });
  const errorToast = t.mock.method(toast, "error", () => {});
  const makeUrl = t.mock.method(URL, "createObjectURL", () => assert.fail("partial export downloaded"));

  await act(async () => ui.button("Export CSV").click());
  await act(async () => pending[0].reject(new Error("synthetic stream failure")));
  assert.deepEqual(errorToast.mock.calls[0].arguments, ["Could not export servers to CSV"]);
  assert.equal(ui.button("Export CSV").disabled, false);

  await act(async () => ui.button("Export CSV").click());
  await ui.go("/server/1");
  assert.equal(pending[1].signal.aborted, true);
  assert.equal(errorToast.mock.callCount(), 1);
  assert.equal(makeUrl.mock.callCount(), 0);
  await ui.back();
  assert.equal(ui.button("Export CSV").disabled, false);
});

test("the dashboard grades loader hints independently of the legacy filter", { timeout: 5000 }, async (t) => {
  const ui = await mount(t, "/?mods=1");
  const { LoaderEvidence } = await import("../src/gen/worker_pb.ts");
  const [advertised, named, none, legacy] = page(8, 4);
  await ui.reply(0, [
    { ...advertised, loaderEvidence: LoaderEvidence.ADVERTISED },
    { ...named, loaderEvidence: LoaderEvidence.VERSION_NAME },
    { ...none, loaderEvidence: LoaderEvidence.NONE, requiresMods: true },
    { ...legacy, requiresMods: true },
  ]);
  assert.equal(ui.request(0).requiresMods, true);
  const [advertisedCard, namedCard, noneCard, legacyCard] = ui.cards().map((link) => link.closest(".group"));
  assert.match(advertisedCard.textContent, /Loader advertised/);
  assert.match(namedCard.textContent, /Loader in version name/);
  assert.doesNotMatch(noneCard.textContent, /Loader|mods flag/);
  assert.match(legacyCard.textContent, /Legacy mods flag/);
});

test("queue membership gates dashboard adds and updates after adding and removing", { timeout: 5000 }, async (t) => {
  const ui = await mount(t, "/?online=1");
  const [first, second] = page(7, 2);
  const entry = ({ id, ip, port }) => ({ serverId: id, ip, port, canRun: false, checks: [] });
  const queue = (servers) => ({ entries: servers.map(entry), developmentPorts: [] });
  const initial = Promise.withResolvers();
  ui.listAdvanced.mock.mockImplementation(() => initial.promise);
  await ui.reply(0, [first, second]);
  const activeReads = ui.listAdvanced.mock.calls.filter(({ arguments: args }) => !args[1].signal.aborted);
  assert.equal(activeReads.length, 1);
  assert.equal(ui.button(`Loading · ${first.ip}`)?.disabled, true);
  assert.equal(ui.button(`Add to Advanced · ${second.ip}`), undefined);

  await act(async () => initial.resolve(queue([second])));
  const card = (server) => ui.cards().find((link) => link.textContent === server.ip).closest(".group");
  const add = (server) => ui.button(`Add to Advanced · ${server.ip}`);
  assert.match(card(second).textContent, /In queue/);
  assert.equal(add(second), undefined);
  assert.equal(ui.button(`Remove from queue · ${second.ip}`), undefined);

  const saving = Promise.withResolvers();
  const refresh = Promise.withResolvers();
  const promote = t.mock.method(ui.client, "promoteToAdvanced", () => saving.promise);
  const addButton = add(first);
  await act(async () => {
    addButton.click();
    addButton.click();
  });
  assert.equal(ui.button(`Adding to Advanced… · ${first.ip}`)?.disabled, true);
  assert.deepEqual(promote.mock.calls.map(({ arguments: args }) => args), [[{ serverId: first.id }]]);
  ui.listAdvanced.mock.mockImplementation(() => refresh.promise);
  await act(async () => saving.resolve({}));
  assert.match(card(first).textContent, /In queue/);
  assert.equal(add(first), undefined);
  await act(async () => refresh.resolve(queue([first, second])));

  await ui.go("/advanced");
  const afterRemoval = Promise.withResolvers();
  ui.listAdvanced.mock.mockImplementation(() => afterRemoval.promise);
  const remove = t.mock.method(ui.client, "removeFromAdvanced", async () => ({}));
  await act(async () => ui.button(`Remove from queue · ${first.ip}`).click());
  assert.deepEqual(remove.mock.calls[0].arguments, [{ serverId: first.id }]);
  assert.equal(Boolean(ui.button(`Remove from queue · ${first.ip}`)), false);
  assert.ok(ui.button(`Remove from queue · ${second.ip}`));
  await ui.go("/?online=1");
  assert.ok(add(first));
  assert.match(card(second).textContent, /In queue/);
  await act(async () => afterRemoval.resolve(queue([second])));
  assert.ok(add(first));
  assert.equal(promote.mock.callCount(), 1);
});

test("queue membership waits for a complete read after recovering from an error", { timeout: 5000 }, async (t) => {
  const ui = await mount(t, "/?online=1");
  const [first, second] = page(7, 2);
  ui.listAdvanced.mock.mockImplementation(async () => {
    throw new ConnectError("synthetic queue read failure", Code.Unavailable);
  });
  await ui.reply(0, [first, second]);
  await act(async () => t.mock.timers.tick(1000));
  const add = (server) => ui.button(`Add to Advanced · ${server.ip}`);
  assert.ok(add(first));
  assert.ok(add(second));

  const saving = Promise.withResolvers();
  const refresh = Promise.withResolvers();
  ui.listAdvanced.mock.mockImplementation(() => refresh.promise);
  t.mock.method(ui.client, "promoteToAdvanced", () => saving.promise);
  await act(async () => add(first).click());
  t.after(() => onlineManager.setOnline(true));
  await act(async () => {
    onlineManager.setOnline(false);
    saving.resolve({});
  });
  assert.match(ui.cards()[0].closest(".group").textContent, /In queue/);
  assert.equal(ui.button(`Loading · ${second.ip}`)?.disabled, true);

  await act(async () => onlineManager.setOnline(true));
  assert.match(ui.cards()[0].closest(".group").textContent, /In queue/);
  assert.equal(ui.button(`Loading · ${second.ip}`)?.disabled, true);

  await act(async () => refresh.resolve({
    entries: [first, second].map(({ id: serverId }) => ({ serverId })),
    developmentPorts: [],
  }));
  assert.match(ui.cards()[1].closest(".group").textContent, /In queue/);
  assert.equal(add(second), undefined);
});

test("Advanced promotes catalog servers and runs only selected provisioned entries", { timeout: 5000 }, async (t) => {
  const ui = await mount(t, "/?online=1", undefined, true);
  const { AdvancedLoginOutcome: Outcome, AdvancedWhitelistEvidence: Whitelist } = await import("../src/gen/api_pb.ts");
  const servers = page(7, 3);
  const queue = { entries: servers.slice(1).map(({ id, ip, port, versionName }) => ({
    serverId: id, ip, port, versionName, canRun: id === 6, checks: [],
  })), developmentPorts: [25575] };
  const promote = t.mock.method(ui.client, "promoteToAdvanced", async ({ serverId }) => {
    const { ip, port, versionName } = servers[0];
    queue.entries = [{ serverId, ip, port, versionName, canRun: true, checks: [] }, ...queue.entries];
    return {};
  });
  const register = t.mock.method(ui.client, "registerAdvancedStand", async () => ({}));
  const remove = t.mock.method(ui.client, "removeFromAdvanced", async ({ serverId }) => {
    queue.entries = queue.entries.filter((entry) => entry.serverId !== serverId);
    return {};
  });
  ui.listAdvanced.mock.mockImplementation(async () => ({ ...queue }));
  const pending = Promise.withResolvers();
  const run = t.mock.method(ui.client, "runAdvancedChecks", async () => pending.promise);

  await ui.reply(0, servers);
  const promoteButton = ui.button("Add to Advanced · server-7.example.test");
  await act(async () => promoteButton.click());
  assert.deepEqual(promote.mock.calls[0].arguments, [{ serverId: 7 }]);
  assert.equal(ui.window.location.pathname, "/");

  const nav = ui.document.querySelector('nav a[href="/advanced"]');
  await act(async () => nav.click());
  assert.equal(ui.document.querySelector("h1").textContent, "Advanced");
  const stand = ui.document.querySelector("form select");
  assert.deepEqual([...stand.options].map((option) => option.value), ["25575"]);
  await act(async () => ui.button("Register stand").click());
  assert.deepEqual(register.mock.calls[0].arguments, [{ port: 25575 }]);
  const viewOnly = ui.document.querySelector('input[aria-label="Select for checks · server-5.example.test"]');
  assert.equal(viewOnly.disabled, true);
  await act(async () => ui.button("Select runnable servers").click());
  await act(async () => ui.button("Run checks (2)").click());
  assert.deepEqual(run.mock.calls[0].arguments, [{ serverIds: [7, 6] }]);
  assert.equal(ui.button("Running checks…").disabled, true);
  assert.equal(ui.button("Remove from queue · server-5.example.test").disabled, true);

  const first = queue.entries[0];
  const outcomes = [
    [Outcome.ENTERED_PLAY, Outcome.REFUSED, Whitelist.KNOWN_ENTERED_FRESH_REFUSED],
    [Outcome.PROFILE_ONLY, Outcome.AUTHENTICATION_REQUIRED, Whitelist.UNKNOWN],
    [Outcome.REFUSED, Outcome.REFUSED, Whitelist.UNKNOWN],
    [Outcome.UNAVAILABLE, Outcome.UNSUPPORTED, Whitelist.UNKNOWN],
    [Outcome.REFUSED, Outcome.ENTERED_PLAY, Whitelist.FRESH_PROFILE_ENTERED],
  ];
  queue.entries = [{ ...first, checks: outcomes.map(([knownProfile, freshProfile, whitelistEvidence], index) => ({
    checkedAt: `2026-03-01T10:0${4 - index}:00Z`,
    protocol: index === 3 ? undefined : 767,
    knownProfile, freshProfile, whitelistEvidence,
  })) }, ...queue.entries.slice(1)];
  const olderResult = { ...queue };
  queue.entries = [...queue.entries, { ...first, serverId: 4, ip: "server-4.example.test", checks: [] }];
  await act(async () => pending.resolve({ queue: olderResult, failures: [] }));
  assert.match(ui.document.body.textContent, /server-4\.example\.test/);
  const firstReport = ui.document.querySelector("article");
  assert.deepEqual([...firstReport.querySelectorAll("tbody tr")].map((row) =>
    [...row.cells].slice(1).map((cell) => cell.textContent)), [
    ["767", "Responded", "Entered Play", "Refused", "Compatible", "Possible whitelist"],
    ["767", "Responded", "Login profile only", "Authentication required", "Unknown", "Unknown"],
    ["767", "Responded", "Refused", "Refused", "Refused", "Unknown"],
    ["N/A", "Unavailable", "Unavailable", "Unsupported", "Unknown", "Unknown"],
    ["767", "Responded", "Refused", "Entered Play", "Compatible", "Fresh profile entered"],
  ]);
  assert.equal(firstReport.querySelector("time").dateTime, "2026-03-01T10:04:00Z");
  await ui.go("/?online=1");
  assert.doesNotMatch(ui.document.body.textContent, /Possible whitelist|Fresh profile entered/);
  await ui.go("/advanced");
  assert.match(ui.document.body.textContent, /Possible whitelist/);
  await act(async () => ui.button("Remove from queue · server-5.example.test").click());
  assert.deepEqual(remove.mock.calls[0].arguments, [{ serverId: 5 }]);
  assert.doesNotMatch(ui.document.body.textContent, /server-5\.example\.test/);
});

test("Advanced splits large selections and retries only unfinished checks", { timeout: 5000 }, async (t) => {
  const ui = await mount(t, "/?online=1");
  const queue = {
    entries: page(6, 6).map(({ id, ip, port, versionName }) => ({
      serverId: id, ip, port, versionName, canRun: true, checks: [], developmentOnly: id === 1,
    })), developmentPorts: [],
  };
  ui.listAdvanced.mock.mockImplementation(async () => queue);
  const secondBatch = Promise.withResolvers();
  const run = t.mock.method(ui.client, "runAdvancedChecks", async ({ serverIds }) => {
    if (serverIds.includes(1)) return secondBatch.promise;
    return { queue, failures: serverIds.includes(6) ? [{ serverId: 5, message: "Check interrupted" }] : [] };
  });
  await ui.go("/advanced");
  assert.equal(ui.document.querySelector('article a[href="/server/1"]'), null);
  await act(async () => ui.button("Select runnable servers").click());
  await act(async () => ui.button("Run checks (6)").click());
  assert.deepEqual(run.mock.calls.map((call) => call.arguments[0].serverIds), [[6, 5, 4, 3], [2, 1]]);
  await ui.go("/server/6");
  await ui.go("/advanced");
  assert.equal(ui.button("Run checks (6)").disabled, true);
  await act(async () => secondBatch.resolve({ queue, failures: [{ serverId: 2, message: "Check interrupted" }] }));
  assert.match(ui.document.querySelector('[role="alert"]').textContent, /server-5\.example\.test.*server-2\.example\.test/);
  await act(async () => ui.button("Run checks (2)").click());
  assert.deepEqual(run.mock.calls[2].arguments[0].serverIds, [5, 2]);
  assert.equal(ui.document.querySelector('[role="alert"]'), null);
});

test("Advanced reconciles a rejected chunk while away and selects only confirmed failures and unsent targets", { timeout: 5000 }, async (t) => {
  const ui = await mount(t, "/server/10");
  const { AdvancedLoginOutcome: Outcome, AdvancedWhitelistEvidence: Whitelist } = await import("../src/gen/api_pb.ts");
  let queue = {
    entries: page(10, 10).map(({ id, ip, port }) => ({ serverId: id, ip, port, canRun: true, checks: [] })),
    developmentPorts: [],
  };
  const list = ui.listAdvanced;
  list.mock.mockImplementation(async () => queue);
  const secondBatch = Promise.withResolvers();
  const run = t.mock.method(ui.client, "runAdvancedChecks", async ({ serverIds }) => {
    if (serverIds.includes(6)) return secondBatch.promise;
    return { queue, failures: serverIds.includes(10) ? [{ serverId: 9, message: "Check interrupted" }] : [] };
  });

  await ui.go("/advanced");
  await act(async () => ui.button("Select runnable servers").click());
  await act(async () => ui.button("Run checks (10)").click());
  assert.deepEqual(run.mock.calls.map((call) => call.arguments[0].serverIds), [[10, 9, 8, 7], [6, 5, 4, 3]]);
  await ui.go("/server/10");
  const listCallsBeforeRejection = list.mock.callCount();
  const checkedAt = "2026-03-01T10:00:00Z";
  queue = { ...queue, entries: queue.entries.map((entry) => entry.serverId === 6 ? {
    ...entry,
    checks: [{
      checkedAt, protocol: 767, knownProfile: Outcome.ENTERED_PLAY, freshProfile: Outcome.REFUSED,
      whitelistEvidence: Whitelist.KNOWN_ENTERED_FRESH_REFUSED,
    }],
  } : entry) };
  await act(async () => secondBatch.reject(new ConnectError("synthetic response failure", Code.Internal)));
  assert.equal(list.mock.callCount(), listCallsBeforeRejection + 1);
  assert.equal(run.mock.callCount(), 2);

  await ui.go("/advanced");
  assert.equal(ui.document.querySelector("#advanced-server-6").closest("article").querySelector("time").dateTime, checkedAt);
  assert.deepEqual([...ui.document.querySelectorAll('[role="alert"] li')].map((item) => item.textContent), [
    "server-9.example.test · Check interrupted",
    "server-6.example.test · Submitted, outcome unknown",
    "server-5.example.test · Submitted, outcome unknown",
    "server-4.example.test · Submitted, outcome unknown",
    "server-3.example.test · Submitted, outcome unknown",
    "server-2.example.test · Unsent",
    "server-1.example.test · Unsent",
  ]);
  const selected = [...ui.document.querySelectorAll('input[type="checkbox"]:checked')].map((input) => input.ariaLabel);
  assert.deepEqual(selected, [9, 2, 1].map((id) => `Select for checks · server-${id}.example.test`));
  await act(async () => ui.button("Run checks (3)").click());
  assert.deepEqual(run.mock.calls[2].arguments[0].serverIds, [9, 2, 1]);
  assert.equal(ui.document.querySelector('[role="alert"]'), null);
});

test("Advanced edits and resets permission independently of observations and legacy roles", { timeout: 5000 }, async (t) => {
  const ui = await mount(t, "/?online=1");
  const { PlayerStatus } = await import("../src/gen/api_pb.ts");
  const observedAt = "2026-03-01T10:02:00Z";
  const record = {
    player: { id: 8, serverId: 7, name: "PlayerEight", status: PlayerStatus.REGULAR, lastSeenAt: observedAt },
    manualPermissionLevel: 4, observedPermissionLevel: 2, observedAt,
  };
  ui.listAdvanced.mock.mockImplementation(async () => ({
    entries: [{ serverId: 7, ip: "192.0.2.7", port: 25565, canRun: false, checks: [] }], developmentPorts: [],
  }));
  const listPlayers = t.mock.method(ui.client, "listAdvancedPlayers", async () => ({ players: [record] }));
  const firstSave = Promise.withResolvers();
  const setPermission = t.mock.method(ui.client, "setAdvancedPlayerPermission", async ({ manualPermissionLevel }) => {
    if (manualPermissionLevel === 0) await firstSave.promise;
    record.manualPermissionLevel = manualPermissionLevel;
    return {};
  });
  const updatePlayer = t.mock.method(ui.client, "updatePlayer", async ({ status }) => {
    record.player.status = status;
    return {};
  });
  await ui.go("/advanced");
  assert.equal(listPlayers.mock.callCount(), 0);
  await act(async () => ui.button("Server players · 192.0.2.7").click());
  let table = ui.document.querySelector("article table");
  let select = table.querySelector("select");
  assert.deepEqual([...select.options].map((option) => option.value), ["", "0", "1", "2", "3", "4"]);
  assert.equal(select.value, "4");
  await ui.selectValue(select, "0");
  await act(async () => ui.button("Server players · 192.0.2.7").click());
  await act(async () => ui.button("Server players · 192.0.2.7").click());
  table = ui.document.querySelector("article table");
  select = table.querySelector("select");
  assert.equal(select.closest("fieldset").disabled, true);
  await act(async () => firstSave.resolve());
  assert.equal(select.closest("fieldset").disabled, false);
  assert.equal(select.value, "0");
  await ui.selectValue(select, "");
  assert.equal(select.value, "");
  assert.deepEqual(setPermission.mock.calls.map((call) => call.arguments[0]), [
    { serverId: 7, playerId: 8, manualPermissionLevel: 0 },
    { serverId: 7, playerId: 8, manualPermissionLevel: undefined },
  ]);
  assert.match(table.textContent, /2 · Gameplay commands/);
  assert.equal(table.querySelector("time").dateTime, observedAt);
  assert.equal(updatePlayer.mock.callCount(), 0);
  await act(async () => ui.button("Admin").click());
  assert.deepEqual(updatePlayer.mock.calls[0].arguments, [{ id: 8, status: PlayerStatus.ADMIN }]);
  assert.equal(setPermission.mock.callCount(), 2);
});

test("Advanced reports both an older Panel and an unavailable check service", { timeout: 5000 }, async (t) => {
  const ui = await mount(t, "/?online=1");
  const queue = {
    entries: [{ serverId: 7, ip: "127.0.0.1", port: 25565, canRun: true, checks: [] }], developmentPorts: [],
  };
  let panelSupportsAdvanced = false;
  ui.listAdvanced.mock.mockImplementation(async () => {
    if (!panelSupportsAdvanced) throw new ConnectError("synthetic older Panel", Code.Unimplemented);
    return queue;
  });
  let checkError = Code.ResourceExhausted;
  t.mock.method(ui.client, "runAdvancedChecks", async () => {
    if (checkError !== undefined) throw new ConnectError("synthetic worker failure", checkError);
    return { queue, failures: [] };
  });
  const toastError = t.mock.method(toast, "error", () => {});
  t.mock.method(ui.client, "promoteToAdvanced", async () => {
    throw new ConnectError("synthetic older Panel", Code.Unimplemented);
  });
  await ui.reply(0, page(7));
  await act(async () => ui.button("Add to Advanced · server-7.example.test").click());
  assert.equal(toastError.mock.calls[0].arguments[0], "This Panel version does not support Advanced.");
  assert.ok(ui.button("Add to Advanced · server-7.example.test"));
  await ui.go("/advanced");
  assert.match(ui.document.querySelector('[role="alert"]').textContent, /Panel version does not support Advanced/);
  panelSupportsAdvanced = true;
  await act(async () => ui.button("Refresh queue").click());
  await act(async () => ui.button("Select runnable servers").click());
  await act(async () => ui.button("Run checks (1)").click());
  assert.match(ui.document.querySelector('[role="alert"]').textContent, /Another Advanced check is already running/);
  assert.match(ui.document.querySelector('[role="alert"] li').textContent, /Unsent/);
  assert.equal(ui.button("Run checks (1)").disabled, false);
  checkError = Code.Unavailable;
  await act(async () => ui.button("Run checks (1)").click());
  assert.match(ui.document.querySelector('[role="alert"]').textContent, /Advanced checks are currently unavailable/);
  assert.match(ui.document.querySelector('[role="alert"] li').textContent, /Submitted, outcome unknown/);
  assert.equal(ui.button("Run checks").disabled, true);
  checkError = undefined;
  await act(async () => ui.button("Select runnable servers").click());
  await act(async () => ui.button("Run checks (1)").click());
  assert.equal(ui.document.querySelector('[role="alert"]'), null);
  assert.match(ui.document.body.textContent, /Checks finished/);
});
