import type { JoinStatus } from "@/types";

export const SERVER_FLAG_FIELDS = ["is_checked", "is_crashed"] as const;
export type ServerFlagField = (typeof SERVER_FLAG_FIELDS)[number];

export const JOIN_STATUSES: JoinStatus[] = [
  "Undetermined",
  "Spoofable",
  "Whitelist",
  "Password",
  "Modded",
  "Broken",
];

export const JOIN_STATUS_COLOR: Record<JoinStatus, string> = {
  Undetermined: "gray",
  Spoofable: "green",
  Whitelist: "amber",
  Password: "blue",
  Modded: "purple",
  Broken: "red",
};
