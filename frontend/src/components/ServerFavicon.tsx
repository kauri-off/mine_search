import { useState } from "react";
import { cn } from "@/cn";
import { safeFavicon } from "@/utils/sanitize";

interface ServerFaviconProps {
  src: string | null;
  size: "sm" | "lg";
}

export const ServerFavicon = ({ src, size }: ServerFaviconProps) => {
  const [failed, setFailed] = useState(false);
  const safe = failed ? null : safeFavicon(src);
  const box = size === "sm" ? "w-8 h-8 rounded" : "w-14 h-14 rounded-lg";

  if (safe) {
    return (
      <img
        src={safe}
        alt=""
        onError={() => setFailed(true)}
        className={cn(box, "shrink-0")}
        style={{ imageRendering: "pixelated" }}
      />
    );
  }

  const cells = size === "sm" ? 4 : 16;
  return (
    <div
      className={cn(
        box,
        "shrink-0 bg-surface grid gap-0.5",
        size === "sm" ? "grid-cols-2 p-0.5" : "grid-cols-4 p-1",
      )}
    >
      {Array.from({ length: cells }).map((_, i) => (
        <div key={i} className="rounded-sm bg-border" />
      ))}
    </div>
  );
};
