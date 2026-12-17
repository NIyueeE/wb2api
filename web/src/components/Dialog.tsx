import { type ReactNode, useEffect, useRef } from "react";
import { createPortal } from "react-dom";

import { cx } from "../lib/cx";

interface DialogProps {
  open: boolean;
  onClose: () => void;
  children: ReactNode;
  className?: string;
  /** When false, Esc and backdrop clicks do not close the dialog. */
  dismissible?: boolean;
  labelledBy?: string;
  placement?: "center" | "bottom";
}

const FOCUSABLE =
  'a[href], button:not([disabled]), input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])';

/**
 * An accessible modal overlay. It renders in a portal, traps Tab focus,
 * restores focus to the trigger, closes on Escape/backdrop when allowed, and
 * locks page scrolling.
 */
export function Dialog({
  open,
  onClose,
  children,
  className,
  dismissible = true,
  labelledBy,
  placement = "center",
}: DialogProps) {
  const panelRef = useRef<HTMLDivElement>(null);
  const overlayRef = useRef<HTMLDivElement>(null);
  const onCloseRef = useRef(onClose);

  useEffect(() => {
    onCloseRef.current = onClose;
  }, [onClose]);

  useEffect(() => {
    if (!open) {
      return;
    }
    const previous = document.activeElement as HTMLElement | null;
    document.documentElement.classList.add("modal-open");
    const focusTimer = window.setTimeout(() => {
      const panel = panelRef.current;
      if (!panel) {
        return;
      }
      const target =
        panel.querySelector<HTMLElement>("[data-autofocus]") ??
        panel.querySelector<HTMLElement>(FOCUSABLE) ??
        panel;
      target.focus();
    }, 0);
    return () => {
      window.clearTimeout(focusTimer);
      document.documentElement.classList.remove("modal-open");
      if (previous?.isConnected) {
        previous.focus();
      }
    };
  }, [open]);

  useEffect(() => {
    if (!open) {
      return;
    }
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        if (dismissible) {
          event.preventDefault();
          onCloseRef.current();
        }
        return;
      }
      if (event.key !== "Tab") {
        return;
      }
      const panel = panelRef.current;
      if (!panel) {
        return;
      }
      const focusable = [...panel.querySelectorAll<HTMLElement>(FOCUSABLE)].filter(
        (element) => element.tabIndex !== -1 && element.getClientRects().length > 0,
      );
      if (focusable.length === 0) {
        event.preventDefault();
        panel.focus();
        return;
      }
      const first = focusable[0];
      const last = focusable[focusable.length - 1];
      const active = document.activeElement;
      if (event.shiftKey) {
        if (active === first || !panel.contains(active)) {
          event.preventDefault();
          last.focus();
        }
      } else if (active === last || !panel.contains(active)) {
        event.preventDefault();
        first.focus();
      }
    };
    document.addEventListener("keydown", onKeyDown, true);
    return () => document.removeEventListener("keydown", onKeyDown, true);
  }, [open, dismissible]);

  useEffect(() => {
    if (!open) {
      return;
    }
    const overlay = overlayRef.current;
    if (!overlay) {
      return;
    }
    // Backdrop dismissal is mouse convenience; the dialog also closes from its
    // visible close control and (when dismissible) Escape. Listening natively
    // keeps the backdrop out of the accessibility tree as an interactive node.
    const onMouseDown = (event: globalThis.MouseEvent) => {
      if (dismissible && event.target === overlay) {
        onCloseRef.current();
      }
    };
    overlay.addEventListener("mousedown", onMouseDown);
    return () => overlay.removeEventListener("mousedown", onMouseDown);
  }, [open, dismissible]);

  if (!open) {
    return null;
  }

  return createPortal(
    <div
      ref={overlayRef}
      className={cx("modal-overlay", placement === "bottom" && "modal-overlay-bottom")}
    >
      <div
        ref={panelRef}
        className={cx("dialog", className)}
        role="dialog"
        aria-modal="true"
        aria-labelledby={labelledBy}
        tabIndex={-1}
      >
        {children}
      </div>
    </div>,
    document.body,
  );
}
