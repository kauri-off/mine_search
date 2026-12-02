const ADDR = /^(\d{1,3})\.(\d{1,3})\.(\d{1,3})\.(\d{1,3})(?::(\d{1,5}))?$/;

export function isValidAddr(value: string): boolean {
  const match = ADDR.exec(value);
  if (!match) return false;
  const octets = match.slice(1, 5).map(Number);
  if (octets.some((o) => o > 255)) return false;
  if (match[5] === undefined) return true;
  const port = Number(match[5]);
  return port >= 1 && port <= 65535;
}

export function parseAddrLines(raw: string): { valid: string[]; invalidCount: number } {
  const valid = new Set<string>();
  let invalidCount = 0;
  for (const line of raw.split(/\r?\n/)) {
    const addr = line.trim();
    if (!addr) continue;
    if (isValidAddr(addr)) valid.add(addr);
    else invalidCount++;
  }
  return { valid: [...valid], invalidCount };
}

export const serverPath = (serverId: number) => `/server/${serverId}`;

export function formatAddress(ip: string, port: number): string {
  if (!port || port === 25565) return ip;
  const host = ip.includes(":") ? `[${ip}]` : ip;
  return `${host}:${port}`;
}
