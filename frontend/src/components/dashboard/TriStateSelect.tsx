import { SegmentedSwitch } from "@/components/SegmentedSwitch";

interface TriStateSelectProps {
  value: boolean | null;
  onChange: (next: boolean | null) => void;
  labelAll: string;
  labelYes: string;
  labelNo: string;
  labelledBy?: string;
}

export function TriStateSelect({ value, onChange, labelAll, labelYes, labelNo, labelledBy }: TriStateSelectProps) {
  return (
    <SegmentedSwitch<boolean | null>
      value={value}
      onChange={onChange}
      labelledBy={labelledBy}
      options={[
        { value: null, label: labelAll, pillClass: "bg-border", textClass: "text-slate-200", borderClass: "border-border" },
        { value: true, label: labelYes, pillClass: "bg-indigo-600/40", textClass: "text-indigo-200", borderClass: "border-indigo-600/50" },
        { value: false, label: labelNo, pillClass: "bg-red-600/40", textClass: "text-red-200", borderClass: "border-red-600/50" },
      ]}
    />
  );
}
