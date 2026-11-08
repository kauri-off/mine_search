import { useQuery } from "@tanstack/react-query";
import { PieChart, Pie, Cell, Tooltip, BarChart, Bar, XAxis, YAxis, ResponsiveContainer, Legend } from "recharts";
import { Server, Wifi, Unlock, Skull, Wrench, Users, ShieldCheck, Activity, Database, Image } from "lucide-react";
import { serverApi } from "@/api/client";
import { ErrorState } from "@/components";
import { useTranslation } from "@/i18n";

function StatCard({
  label,
  value,
  icon: Icon,
  iconClass = "text-indigo-400",
}: {
  label: string;
  value: string | number;
  icon: React.FC<{ className?: string }>;
  iconClass?: string;
}) {
  return (
    <div className="bg-panel border border-border rounded-xl p-5 min-w-0">
      <div className="flex items-center justify-between gap-2 mb-3">
        <span className="text-xs text-muted uppercase tracking-wide font-medium truncate" title={label}>
          {label}
        </span>
        <Icon className={`w-4 h-4 shrink-0 ${iconClass}`} />
      </div>
      <span className="text-2xl sm:text-3xl font-bold text-slate-100 tabular-nums break-words">{value}</span>
    </div>
  );
}

const tooltipStyle = {
  contentStyle: {
    backgroundColor: "var(--color-panel)",
    border: "1px solid var(--color-border)",
    borderRadius: "8px",
  },
  itemStyle: { color: "var(--color-slate-200)" },
  labelStyle: { color: "var(--color-muted)" },
};

const legendText = (value: string) => <span style={{ color: "var(--color-muted)", fontSize: 12 }}>{value}</span>;

const truncateLabel = (value: string) => (value.length > 22 ? `${value.slice(0, 21)}…` : value);

const StatsSkeleton = () => (
  <div aria-busy="true" className="flex-1 overflow-hidden px-3 py-3 sm:px-6 sm:py-5 animate-pulse">
    <div className="h-7 w-40 bg-surface rounded mb-6" />
    <div className="grid grid-cols-2 sm:grid-cols-3 lg:grid-cols-4 xl:grid-cols-6 gap-3">
      {Array.from({ length: 11 }).map((_, i) => (
        <div key={i} className="h-28 bg-panel border border-border rounded-xl" />
      ))}
    </div>
  </div>
);

interface DonutProps {
  title: string;
  data: { name: string; value: number }[];
  colors: [string, string];
}

const Donut = ({ title, data, colors }: DonutProps) => (
  <div className="bg-panel border border-border rounded-xl p-5">
    <h2 className="text-xs font-semibold text-muted uppercase tracking-wide mb-4">{title}</h2>
    <div role="img" aria-label={`${title}: ${data.map((d) => `${d.name} ${d.value}`).join(", ")}`}>
      <ResponsiveContainer width="100%" height={200}>
        <PieChart>
          <Pie
            data={data}
            cx="50%"
            cy="50%"
            innerRadius={50}
            outerRadius={75}
            dataKey="value"
            paddingAngle={2}
            stroke="var(--color-panel)"
            strokeWidth={2}
            isAnimationActive={false}
          >
            <Cell fill={colors[0]} />
            <Cell fill={colors[1]} />
          </Pie>
          <Tooltip {...tooltipStyle} />
          <Legend formatter={legendText} />
        </PieChart>
      </ResponsiveContainer>
    </div>
  </div>
);

export const Stats = () => {
  const { t } = useTranslation();

  const { data: stats, isLoading, isError, refetch } = useQuery({
    queryKey: ["stats"],
    queryFn: serverApi.fetchStats,
  });

  if (isLoading) return <StatsSkeleton />;
  if (isError || !stats) {
    return (
      <div className="flex-1 flex items-center justify-center">
        <ErrorState message={t.feedback.statsError} onRetry={() => refetch()} />
      </div>
    );
  }

  const n = (v: number) => v.toLocaleString();
  const mb = (v: number) => `${v.toFixed(2)} ${t.common.mb}`;

  const licenseData = [
    { name: t.stats.licensed, value: stats.total_servers - stats.cracked_servers },
    { name: t.stats.cracked, value: stats.cracked_servers },
  ];
  const onlineData = [
    { name: t.stats.online, value: stats.online_servers },
    { name: t.stats.offline, value: stats.total_servers - stats.online_servers },
  ];
  const versionData = stats.version_distribution.map((v) => ({
    name: v.version || t.stats.unknown,
    count: v.count,
  }));
  const avgPing = stats.avg_ping != null ? `${Math.round(stats.avg_ping)} ${t.common.ms}` : t.common.notAvailable;

  return (
    <div className="flex-1 overflow-y-auto overscroll-contain">
      <div className="px-3 py-3 sm:px-6 sm:py-5 max-w-screen-2xl mx-auto">
        <h1 className="text-xl font-bold text-slate-100 mb-6">{t.stats.title}</h1>

        <section className="grid grid-cols-2 sm:grid-cols-3 lg:grid-cols-4 xl:grid-cols-6 gap-3 mb-8">
          <StatCard label={t.stats.totalServers} value={n(stats.total_servers)} icon={Server} />
          <StatCard label={t.stats.online} value={n(stats.online_servers)} icon={Wifi} iconClass="text-green-400" />
          <StatCard label={t.stats.cracked} value={n(stats.cracked_servers)} icon={Unlock} iconClass="text-orange-400" />
          <StatCard label={t.stats.crashed} value={n(stats.crashed_servers)} icon={Skull} iconClass="text-red-400" />
          <StatCard label={t.stats.modsRequired} value={n(stats.mod_required_servers)} icon={Wrench} iconClass="text-purple-400" />
          <StatCard label={t.stats.spoofable} value={n(stats.spoofable_servers)} icon={ShieldCheck} iconClass="text-yellow-400" />
          <StatCard label={t.stats.totalPlayers} value={n(stats.total_players)} icon={Users} iconClass="text-sky-400" />
          <StatCard label={t.stats.adminPlayers} value={n(stats.admin_players)} icon={ShieldCheck} iconClass="text-pink-400" />
          <StatCard label={t.stats.avgPing} value={avgPing} icon={Activity} iconClass="text-emerald-400" />
          <StatCard label={t.stats.dbSize} value={mb(stats.db_size_mb)} icon={Database} iconClass="text-slate-400" />
          <StatCard label={t.stats.faviconSize} value={mb(stats.favicon_size_mb)} icon={Image} iconClass="text-slate-400" />
        </section>

        <section className="grid grid-cols-1 lg:grid-cols-2 gap-4 mb-6">
          <Donut title={t.stats.licensedVsCracked} data={licenseData} colors={["var(--color-accent)", "#f97316"]} />
          <Donut title={t.stats.onlineVsOffline} data={onlineData} colors={["#22c55e", "#475569"]} />
        </section>

        {versionData.length > 0 && (
          <div className="bg-panel border border-border rounded-xl p-5 mb-6">
            <h2 className="text-xs font-semibold text-muted uppercase tracking-wide mb-4">{t.stats.topVersions}</h2>
            <ResponsiveContainer width="100%" height={Math.max(200, versionData.length * 28)}>
              <BarChart data={versionData} layout="vertical" margin={{ top: 0, right: 24, bottom: 0, left: 8 }}>
                <XAxis type="number" tick={{ fill: "var(--color-muted)", fontSize: 11 }} axisLine={false} tickLine={false} />
                <YAxis
                  type="category"
                  dataKey="name"
                  width={140}
                  tickFormatter={truncateLabel}
                  tick={{ fill: "var(--color-slate-400)", fontSize: 11 }}
                  axisLine={false}
                  tickLine={false}
                />
                <Tooltip {...tooltipStyle} cursor={{ fill: "rgba(255,255,255,0.02)" }} />
                <Bar dataKey="count" name={t.stats.count} fill="var(--color-accent)" radius={[0, 4, 4, 0]} maxBarSize={18} isAnimationActive={false} />
              </BarChart>
            </ResponsiveContainer>
          </div>
        )}
      </div>
    </div>
  );
};
