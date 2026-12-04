import { useTranslation } from "@/i18n";

const permissionColors = [
  "bg-emerald-950/60 text-emerald-300",
  "bg-sky-950/60 text-sky-300",
  "bg-indigo-950/60 text-indigo-300",
  "bg-violet-950/60 text-violet-300",
  "bg-amber-950/60 text-amber-300",
];

export const PlayerPermission = ({ level }: { level?: number }) => {
  const { t } = useTranslation();
  if (level === undefined || !Number.isInteger(level) || level < 0 || level > 4) {
    return <span className="text-xs text-muted" title={t.advancedPing.permissionUnknown}><span aria-hidden="true">—</span><span className="sr-only">{t.advancedPing.permissionUnknown}</span></span>;
  }
  return (
    <span className={`inline-block rounded-md px-2 py-1 text-xs font-medium ${permissionColors[level]}`}>
      {level} — {t.advancedPing.permissionLevels[level]}
    </span>
  );
};
