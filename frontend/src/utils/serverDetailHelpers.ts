import type { JoinStatus, UpdateServerRequest } from "@/types";
import type { ServerFlagField } from "@/constants/serverDetail";

export function buildFlagUpdate(
  serverIp: string,
  field: ServerFlagField,
  currentValue: boolean,
): UpdateServerRequest {
  return {
    server_ip: serverIp,
    is_checked: field === "is_checked" ? !currentValue : null,
    join_status: null,
    is_crashed: field === "is_crashed" ? !currentValue : null,
  };
}

export function buildJoinStatusUpdate(serverIp: string, status: JoinStatus): UpdateServerRequest {
  return {
    server_ip: serverIp,
    is_checked: null,
    join_status: status,
    is_crashed: null,
  };
}

export function buildChartData(
  history: Array<{ recorded_at: string; players_online: number }>,
  locale: string,
) {
  const short = new Intl.DateTimeFormat(locale, { hour: "2-digit", minute: "2-digit" });
  const full = new Intl.DateTimeFormat(locale, { dateStyle: "medium", timeStyle: "short" });
  return history
    .map((d) => {
      const date = new Date(d.recorded_at);
      return {
        time: d.recorded_at,
        online: d.players_online,
        formattedTime: short.format(date),
        fullTime: full.format(date),
      };
    })
    .reverse();
}
