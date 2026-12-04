import assert from "node:assert/strict";
import { existsSync, readFileSync } from "node:fs";
import { registerHooks } from "node:module";
import { test } from "node:test";
import { JSDOM } from "jsdom";
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { MemoryRouter } from "react-router-dom";
import ts from "typescript";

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

test("the shell links to operator update instructions", { timeout: 5000 }, async (t) => {
  const dom = new JSDOM("<div id='root'></div>", { url: "http://localhost" });
  globalThis.window = dom.window;
  globalThis.document = dom.window.document;
  globalThis.localStorage = dom.window.localStorage;
  globalThis.HTMLElement = dom.window.HTMLElement;
  globalThis.Element = dom.window.Element;
  globalThis.Node = dom.window.Node;
  globalThis.MutationObserver = dom.window.MutationObserver;
  globalThis.getComputedStyle = dom.window.getComputedStyle.bind(dom.window);
  globalThis.requestAnimationFrame = (fn) => setTimeout(fn, 16);
  globalThis.cancelAnimationFrame = clearTimeout;
  globalThis.IS_REACT_ACT_ENVIRONMENT = true;
  localStorage.setItem("lang", "en");
  t.after(() => dom.window.close());
  const { AppShell } = await import("../src/components/AppShell.tsx");
  const { LanguageProvider } = await import("../src/i18n/index.ts");
  const root = createRoot(document.getElementById("root"));

  await act(async () => root.render(
    createElement(LanguageProvider, null, createElement(MemoryRouter, null, createElement(AppShell))),
  ));
  const link = [...document.querySelectorAll("a")].find((item) => item.textContent.trim() === "Update instructions");
  assert.equal(link?.href, "https://github.com/kauri-off/mine_search#updates-and-maintenance");
  assert.doesNotMatch(document.body.textContent, /Update stack/);
  assert.equal(document.querySelector('nav a[href="/advanced"]'), null);
  await act(async () => root.unmount());
});
