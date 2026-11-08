import { useState } from "react";

export type Density = "comfortable" | "compact";

const KEY = "dashboard_density";

function load(): Density {
  try {
    return localStorage.getItem(KEY) === "compact" ? "compact" : "comfortable";
  } catch {
    return "comfortable";
  }
}

export function useDensity(): [Density, (next: Density) => void] {
  const [density, setDensity] = useState<Density>(load);
  const update = (next: Density) => {
    setDensity(next);
    try {
      localStorage.setItem(KEY, next);
    } catch {
      return;
    }
  };
  return [density, update];
}
