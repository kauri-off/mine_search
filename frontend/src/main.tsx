import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import "./index.css";
import App from "./App.tsx";

// See docs/adr/0005-browser-deployment-and-protocol-adapter.md#recover-tabs-after-an-asset-deployment
window.addEventListener("vite:preloadError", () => {
  const key = "vite:lastPreloadReload";
  const last = Number(sessionStorage.getItem(key) ?? 0);
  if (Date.now() - last > 10_000) {
    sessionStorage.setItem(key, String(Date.now()));
    window.location.reload();
  }
});

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <App />
  </StrictMode>,
);
