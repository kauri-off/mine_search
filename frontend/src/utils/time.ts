import { differenceInCalendarDays, format, formatDistanceToNow, isValid, type Locale } from "date-fns";

export function relativeTime(value: string | Date, locale: Locale): string {
  const date = new Date(value);
  if (!isValid(date)) return "—";
  if (Math.abs(differenceInCalendarDays(new Date(), date)) > 7) {
    return format(date, "PP", { locale });
  }
  return formatDistanceToNow(date, { addSuffix: true, locale });
}

export function absoluteTime(value: string | Date, locale: Locale): string {
  const date = new Date(value);
  return isValid(date) ? format(date, "PPpp", { locale }) : "";
}
