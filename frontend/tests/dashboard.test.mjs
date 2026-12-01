import assert from "node:assert/strict";
import { existsSync, readFileSync } from "node:fs";
import { registerHooks } from "node:module";
import { test } from "node:test";
import { notifyManager, QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { JSDOM } from "jsdom";
import { act, createElement, StrictMode } from "react";
import { BrowserRouter, Route, Routes, useNavigate } from "react-router-dom";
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
    ip: `server-${id}.example.test:25565`,
    online: 0,
    max: 10,
    versionName: "1.21",
    updated: "2026-01-01T00:00:00Z",
    descriptionHtml: "Synthetic server",
    wasOnline: true,
  };
});

async function mount(t, path, storedFilters) {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  notifyManager.setScheduler(queueMicrotask);
  const dom = new JSDOM("<div id='root'></div>", { url: `http://localhost${path}` });
  const { window } = dom;
  const { document, HTMLElement, localStorage } = window;
  const globals = { window, document, HTMLElement, localStorage, IS_REACT_ACT_ENVIRONMENT: true };
  Object.assign(globalThis, globals);
  localStorage.setItem("lang", "en");
  if (storedFilters) localStorage.setItem("dashboard_filters", JSON.stringify(storedFilters));
  window.matchMedia = () => ({ matches: false, addEventListener() {}, removeEventListener() {} });
  Object.defineProperties(HTMLElement.prototype, {
    offsetWidth: { get: () => 640 },
    offsetHeight: { get() { return this.hasAttribute("data-index") ? 196 : 392; } },
  });
  HTMLElement.prototype.scrollTo = function ({ top }) { this.scrollTop = top; };

  const { createRoot } = await import("react-dom/client");
  const { Dashboard } = await import("../src/pages/Dashboard.tsx");
  const { LanguageProvider } = await import("../src/i18n/index.ts");
  const { client } = await import("../src/api/client.ts");
  const { JoinStatus } = await import("../src/gen/api_pb.ts");
  t.mock.method(globalThis, "fetch", () => assert.fail("unexpected network request"));
  const requests = [];
  t.mock.method(client, "listServers", (request) => {
    const response = Promise.withResolvers();
    requests.push({ ...response, request });
    return response.promise;
  });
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
    return createElement(Routes, null,
      createElement(Route, { path: "/", element: createElement(Dashboard) }),
      createElement(Route, { path: "/server/:ip", element: createElement("h1", null, "Server detail") }));
  }
  await act(async () => root.render(createElement(StrictMode, null,
    createElement(QueryClientProvider, { client: queryClient }, createElement(LanguageProvider, null,
      createElement(BrowserRouter, null, createElement(TestRoutes)))))));

  const search = () => document.querySelector("input[type=search]");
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
  return {
    window, document, localStorage, requests, search, cards, loaded, button, radio, JoinStatus, copied,
    request: (index) => requests[index]?.request,
    params: () => new URLSearchParams(window.location.search),
    reply: (index, servers) => act(async () => {
      assert.ok(requests[index], `missing ListServers request ${index + 1}`);
      requests[index].resolve({ servers });
    }),
    type: (value) => act(async () => {
      const input = search();
      Object.getOwnPropertyDescriptor(window.HTMLInputElement.prototype, "value").set.call(input, value);
      input.dispatchEvent(new window.Event("input", { bubbles: true }));
    }),
    selectJoin: (value) => act(async () => {
      const select = document.querySelector("select");
      select.value = value;
      select.dispatchEvent(new window.Event("change", { bubbles: true }));
    }),
    scroll: (offset) => act(async () => {
      const element = grid();
      element.scrollTop = offset;
      element.dispatchEvent(new window.Event("scroll"));
    }),
    go: (to) => act(async () => navigate(to)),
    back: (advanceBeforeRender = 0) => act(async () => {
      window.history.back();
      t.mock.timers.tick(2);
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
    limit: 50n, offsetId: undefined, licensed: undefined, checked: undefined,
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

test("a full page fetches one continuation at the last ID and an empty page ends the list", { timeout: 5000 }, async (t) => {
  const ui = await mount(t, "/?online=1");
  assert.equal(ui.request(0).offsetId, undefined);
  await ui.reply(0, page(100, 50));
  assert.equal(ui.requests.length, 1);
  assert.doesNotMatch(ui.document.body.textContent, /End of list/);
  await ui.scroll(48 * 196);
  assert.deepEqual(ui.request(1), { ...ui.request(0), offsetId: 51 });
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
  await ui.reply(0, page(100, 50));
  assert.equal(ui.requests.length, 1);
  await act(async () => ui.cards()[0].click());
  await ui.back();
  assert.deepEqual(ui.request(1), ui.request(0));

  await ui.scroll(48 * 196);
  assert.equal(ui.requests.length, 2);
  await ui.reply(1, page(101, 50));
  assert.deepEqual(ui.request(2), { ...ui.request(0), offsetId: 52 });
  await ui.reply(2, page(51));
  assert.equal(ui.loaded(), "Loaded: 51");
  assert.match(ui.document.body.textContent, /End of list/);
});

for (const action of ["change", "reset"]) {
  test(`a pending continuation remains isolated after a filter ${action}`, { timeout: 5000 }, async (t) => {
    const ui = await mount(t, "/?q=old&online=1", { online: true });
    await ui.reply(0, page(100, 50));
    await ui.scroll(48 * 196);
    assert.equal(ui.request(1).offsetId, 51);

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
    assert.equal(ui.request(2).offsetId, undefined);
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
