import { useSyncExternalStore } from "react";

const XL = "(min-width: 1280px)";
const MD = "(min-width: 768px)";

function subscribe(onChange: () => void) {
  const queries = [window.matchMedia(XL), window.matchMedia(MD)];
  queries.forEach((q) => q.addEventListener("change", onChange));
  return () => queries.forEach((q) => q.removeEventListener("change", onChange));
}

const snapshot = () => (window.matchMedia(XL).matches ? 3 : window.matchMedia(MD).matches ? 2 : 1);

export function useColumns(): number {
  return useSyncExternalStore(subscribe, snapshot);
}
