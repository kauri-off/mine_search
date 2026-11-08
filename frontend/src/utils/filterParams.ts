import { DEFAULT_FILTERS, type BoolFilterKey, type Filters } from "@/constants/dashboardFilters";
import { JOIN_STATUSES } from "@/constants/serverDetail";
import type { JoinStatus } from "@/types";

const BOOL_PARAMS: Record<BoolFilterKey, string> = {
  online: "online",
  licensed: "licensed",
  checked: "checked",
  crashed: "crashed",
  requires_mods: "mods",
  has_players: "players",
  has_none_players: "unclassified",
};

const BOOL_ENTRIES = Object.entries(BOOL_PARAMS) as [BoolFilterKey, string][];

export const parseBool = (value: string | null): boolean | null =>
  value === "1" ? true : value === "0" ? false : null;

export const boolParam = (value: boolean): string => (value ? "1" : "0");

export function hasFilterParams(params: URLSearchParams): boolean {
  return params.has("q") || params.has("join") || BOOL_ENTRIES.some(([, name]) => params.has(name));
}

export function paramsToFilters(params: URLSearchParams): Filters {
  const next: Filters = { ...DEFAULT_FILTERS };
  for (const [key, name] of BOOL_ENTRIES) next[key] = parseBool(params.get(name));
  next.query = params.get("q") || null;
  const join = params.get("join") as JoinStatus | null;
  next.join_status = join && JOIN_STATUSES.includes(join) ? join : null;
  return next;
}

export function filtersToParams(filters: Filters): URLSearchParams {
  const params = new URLSearchParams();
  if (filters.query) params.set("q", filters.query);
  for (const [key, name] of BOOL_ENTRIES) {
    const value = filters[key];
    if (value !== null) params.set(name, boolParam(value));
  }
  if (filters.join_status) params.set("join", filters.join_status);
  return params;
}
