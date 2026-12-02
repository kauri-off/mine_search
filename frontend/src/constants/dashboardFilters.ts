import type { ServerListRequest } from "@/types";

export type Filters = ServerListRequest;

export type ServerFilterValue = Omit<Filters, "limit">;

export const SERVER_SORT_OPTIONS = ["newest", "players", "ping", "updated"] as const;

export type ServerSortOption = typeof SERVER_SORT_OPTIONS[number];

export type FilterFieldKey = keyof ServerFilterValue;

export type BoolFilterKey = Exclude<FilterFieldKey, "query" | "join_status">;

export const EMPTY_FILTER: ServerFilterValue = {
  online: null,
  licensed: null,
  checked: null,
  crashed: null,
  requires_mods: null,
  has_players: null,
  has_none_players: null,
  join_status: null,
  query: null,
};

export const UPDATE_FILTER_FIELDS: FilterFieldKey[] = [
  "query",
  "online",
  "licensed",
  "checked",
  "crashed",
  "requires_mods",
  "has_players",
  "has_none_players",
  "join_status",
];

// See docs/adr/0004-worker-control-and-reporting.md#update-targets-and-discovery-filters
export const SEARCH_FILTER_FIELDS: FilterFieldKey[] = [
  "licensed",
  "requires_mods",
  "has_players",
];

export const STORAGE_KEY = "dashboard_filters";

export const DEFAULT_FILTERS: Filters = {
  limit: 50,
  licensed: null,
  checked: null,
  join_status: null,
  crashed: null,
  has_players: null,
  online: null,
  requires_mods: null,
  has_none_players: null,
  query: null,
};

export function areFiltersDefault(filters: Filters): boolean {
  const keys = Object.keys(DEFAULT_FILTERS).filter(
    (k) => k !== "limit" && k !== "query",
  ) as (keyof Omit<Filters, "limit" | "query">)[];
  const restDefault = keys.every((k) => filters[k] === null);
  const queryDefault = !filters.query;
  return restDefault && queryDefault;
}
