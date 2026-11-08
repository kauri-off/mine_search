import { useEffect } from "react";
import { useNavigate } from "react-router-dom";

const GO_TARGETS: Record<string, string> = { d: "/", s: "/stats", p: "/players", w: "/workers" };
const SEQUENCE_MS = 1000;

const isTyping = (target: EventTarget | null) =>
  target instanceof HTMLElement &&
  (target.isContentEditable || ["INPUT", "TEXTAREA", "SELECT"].includes(target.tagName));

const focusSearch = () => {
  const inputs = document.querySelectorAll<HTMLInputElement>("[data-global-search]");
  const visible = [...inputs].find((el) => el.offsetParent !== null);
  visible?.focus();
  visible?.select();
};

export function useGlobalShortcuts(togglePalette: () => void, openHelp: () => void) {
  const navigate = useNavigate();

  useEffect(() => {
    let pendingGo = 0;

    const onKey = (e: KeyboardEvent) => {
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "k") {
        e.preventDefault();
        togglePalette();
        return;
      }
      if (e.ctrlKey || e.metaKey || e.altKey || e.defaultPrevented) return;
      if (isTyping(e.target) || document.querySelector("[role=dialog]")) return;

      if (pendingGo > Date.now() && GO_TARGETS[e.key]) {
        pendingGo = 0;
        navigate(GO_TARGETS[e.key]);
      } else if (e.key === "g") {
        pendingGo = Date.now() + SEQUENCE_MS;
      } else if (e.key === "/") {
        e.preventDefault();
        focusSearch();
      } else if (e.key === "?") {
        openHelp();
      }
    };

    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [navigate, togglePalette, openHelp]);
}
