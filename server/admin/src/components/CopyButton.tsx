import { useEffect, useRef, useState } from "react";
import { Check, Copy } from "lucide-react";
import { copyText } from "../utils";

interface Props {
  value: string;
  label?: string;
  copiedLabel?: string;
  variant?: "default" | "ghost" | "primary";
}

export function CopyButton({
  value,
  label = "Copy",
  copiedLabel = "Copied",
  variant = "default",
}: Props) {
  const [status, setStatus] = useState<"idle" | "copied" | "failed">("idle");
  const timer = useRef<number | undefined>(undefined);

  useEffect(() => () => window.clearTimeout(timer.current), []);

  async function handleCopy() {
    const ok = await copyText(value);
    setStatus(ok ? "copied" : "failed");
    window.clearTimeout(timer.current);
    timer.current = window.setTimeout(() => setStatus("idle"), 2000);
  }

  const className =
    variant === "primary" ? "btn btn-primary" : variant === "ghost" ? "btn btn-ghost btn-sm" : "btn btn-sm";

  return (
    <button type="button" className={className} onClick={handleCopy} aria-live="polite">
      {status === "copied" ? <Check size={14} aria-hidden /> : <Copy size={14} aria-hidden />}
      <span>{status === "copied" ? copiedLabel : status === "failed" ? "Copy manually" : label}</span>
    </button>
  );
}
