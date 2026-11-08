import { useMemo } from "react";
import { sanitizeChatHtml } from "@/utils/sanitize";
import { cn } from "@/cn";

interface ChatHtmlProps {
  html: string;
  className?: string;
}

export const ChatHtml = ({ html, className }: ChatHtmlProps) => {
  const safe = useMemo(() => sanitizeChatHtml(html), [html]);
  return <div className={cn("motd", className)} dangerouslySetInnerHTML={{ __html: safe }} />;
};
