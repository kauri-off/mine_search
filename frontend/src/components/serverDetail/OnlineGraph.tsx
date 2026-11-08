import { AreaChart, Area, XAxis, YAxis, CartesianGrid, Tooltip, ResponsiveContainer } from "recharts";
import { ErrorState } from "@/components";
import { useTranslation } from "@/i18n";

interface ChartDataPoint {
  time: string;
  online: number;
  formattedTime: string;
  fullTime: string;
}

interface OnlineGraphProps {
  data: ChartDataPoint[] | undefined;
  isLoading?: boolean;
  isError?: boolean;
  onRetry?: () => void;
}

const axisTick = { fill: "var(--color-muted)", fontSize: 11 };

export const OnlineGraph = ({ data, isLoading, isError, onRetry }: OnlineGraphProps) => {
  const { t } = useTranslation();
  const peak = data?.reduce((max, d) => Math.max(max, d.online), 0) ?? 0;

  const body = () => {
    if (isLoading) {
      return (
        <div aria-busy="true" className="h-[calc(100%-2.25rem)] animate-pulse flex flex-col justify-between pb-1">
          <div className="flex-1 bg-surface rounded-lg" />
          <div className="flex justify-between mt-3 px-8">
            {Array.from({ length: 5 }).map((_, i) => (
              <div key={i} className="h-2.5 w-10 bg-surface rounded" />
            ))}
          </div>
        </div>
      );
    }
    if (isError || data === undefined) {
      return <ErrorState compact message={t.feedback.historyError} onRetry={onRetry} />;
    }
    if (data.length === 0) {
      return <p className="h-[calc(100%-2.25rem)] flex items-center justify-center text-sm text-faint">{t.feedback.historyEmpty}</p>;
    }
    return (
      <div role="img" aria-label={t.feedback.chartSummary(data.length, peak)} className="h-[calc(100%-2.25rem)]">
        <ResponsiveContainer width="100%" height="100%">
          <AreaChart data={data} margin={{ top: 4, right: 8, bottom: 0, left: -12 }}>
            <defs>
              <linearGradient id="colorOnline" x1="0" y1="0" x2="0" y2="1">
                <stop offset="5%" stopColor="var(--color-accent)" stopOpacity={0.4} />
                <stop offset="95%" stopColor="var(--color-accent)" stopOpacity={0} />
              </linearGradient>
            </defs>
            <CartesianGrid strokeDasharray="3 3" stroke="var(--color-surface)" vertical={false} />
            <XAxis dataKey="time" tickFormatter={(_, i) => data[i]?.formattedTime ?? ""} stroke="var(--color-border-hover)" tick={axisTick} minTickGap={40} />
            <YAxis stroke="var(--color-border-hover)" tick={axisTick} allowDecimals={false} />
            <Tooltip
              contentStyle={{
                backgroundColor: "var(--color-panel)",
                border: "1px solid var(--color-border)",
                borderRadius: "8px",
              }}
              itemStyle={{ color: "var(--color-slate-200)" }}
              labelStyle={{ color: "var(--color-muted)" }}
              labelFormatter={(_, payload) => payload?.[0]?.payload?.fullTime ?? ""}
            />
            <Area
              type="monotone"
              dataKey="online"
              name={t.onlineGraph.online}
              stroke="var(--color-accent)"
              strokeWidth={2}
              fillOpacity={1}
              fill="url(#colorOnline)"
              isAnimationActive={false}
            />
          </AreaChart>
        </ResponsiveContainer>
      </div>
    );
  };

  return (
    <div className="bg-panel border border-border rounded-xl p-5 h-80 select-none">
      <h3 className="text-sm font-semibold text-slate-300 mb-4">{t.onlineGraph.title}</h3>
      {body()}
    </div>
  );
};
