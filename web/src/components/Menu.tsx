import { MoreHorizontal } from "lucide-react";
import { type ReactNode, useEffect, useRef, useState } from "react";

import { useI18n } from "../i18n";
import { cx } from "../lib/cx";

/**
 * A lightweight action menu built on <details>: native open/close, keyboard
 * activation, and no positioning library. A pointerdown outside or Escape
 * closes it.
 */
export function ActionMenu({
  label,
  children,
  align = "right",
}: {
  label?: string;
  children: ReactNode;
  align?: "left" | "right";
}) {
  const { t } = useI18n();
  const ref = useRef<HTMLDetailsElement>(null);
  const [open, setOpen] = useState(false);

  useEffect(() => {
    if (!open) {
      return;
    }
    const close = (event: Event) => {
      const node = ref.current;
      if (!node?.open) {
        return;
      }
      if (event.type === "keydown") {
        if ((event as KeyboardEvent).key === "Escape") {
          node.open = false;
        }
        return;
      }
      if (!node.contains(event.target as Node)) {
        node.open = false;
      }
    };
    document.addEventListener("pointerdown", close);
    document.addEventListener("keydown", close);
    return () => {
      document.removeEventListener("pointerdown", close);
      document.removeEventListener("keydown", close);
    };
  }, [open]);

  return (
    <details
      className="action-menu"
      ref={ref}
      onToggle={(event) => setOpen(event.currentTarget.open)}
    >
      <summary
        className="icon-btn"
        aria-label={label ?? t("common.more")}
        title={label ?? t("common.more")}
      >
        <MoreHorizontal size={15} aria-hidden="true" />
      </summary>
      <div className={cx("menu-panel", align === "left" && "menu-panel-left")} role="menu">
        {children}
      </div>
    </details>
  );
}

export function MenuItem({
  icon,
  children,
  onSelect,
  danger = false,
  disabled = false,
}: {
  icon?: ReactNode;
  children: ReactNode;
  onSelect: () => void;
  danger?: boolean;
  disabled?: boolean;
}) {
  return (
    <button
      type="button"
      role="menuitem"
      className={cx("menu-item", danger && "menu-item-danger")}
      disabled={disabled}
      onClick={(event) => {
        const details = event.currentTarget.closest("details");
        if (details) {
          details.open = false;
        }
        onSelect();
      }}
    >
      {icon}
      <span>{children}</span>
    </button>
  );
}
