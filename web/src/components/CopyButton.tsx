import { Check, Copy } from "lucide-react";
import { useEffect, useRef, useState } from "react";

import { useI18n } from "../i18n";
import { copyText } from "../lib/clipboard";
import { cx } from "../lib/cx";
import { useToast } from "./Toast";

export function CopyButton({
  value,
  label,
  showLabel = false,
  className,
}: {
  value: string;
  label: string;
  showLabel?: boolean;
  className?: string;
}) {
  const { t } = useI18n();
  const toast = useToast();
  const [copied, setCopied] = useState(false);
  const timer = useRef<number | null>(null);

  useEffect(
    () => () => {
      if (timer.current !== null) {
        window.clearTimeout(timer.current);
      }
    },
    [],
  );

  const handleCopy = async () => {
    const ok = await copyText(value);
    if (!ok) {
      toast.push("error", t("common.copyFailed"));
      return;
    }
    setCopied(true);
    if (timer.current !== null) {
      window.clearTimeout(timer.current);
    }
    timer.current = window.setTimeout(() => setCopied(false), 1500);
  };

  return (
    <button
      type="button"
      className={cx(
        "icon-btn icon-btn-sm copy-btn",
        !showLabel && "copy-btn-icon",
        copied && "is-copied",
        className,
      )}
      aria-label={label}
      title={label}
      onClick={() => void handleCopy()}
    >
      {copied ? <Check size={13} aria-hidden="true" /> : <Copy size={13} aria-hidden="true" />}
      {showLabel ? <span>{copied ? t("common.copied") : t("common.copy")}</span> : null}
    </button>
  );
}
