// A small menu that opens at a point or under a control: the project tab's context menu. Arrow keys, Home and End move,
// Enter or Space runs, Esc closes and gives focus back to what opened it, and a click elsewhere closes it.
import { useEffect, useRef } from "react";

export type PopItem = { id: string; label: string; run: () => void; danger?: boolean; disabled?: boolean; why?: string };
export type PopAt = { x: number; y: number };

export function PopMenu({ label, at, items, onClose, restore }: {
  label: string; at: PopAt; items: PopItem[]; onClose: () => void; restore: HTMLElement | null;
}) {
  const ref = useRef<HTMLDivElement>(null);
  const buttons = () => [...(ref.current?.querySelectorAll<HTMLButtonElement>("button:not([disabled])") ?? [])];
  const close = (focusBack: boolean) => { onClose(); if (focusBack) restore?.focus(); };
  useEffect(() => {
    buttons()[0]?.focus();
    const away = (e: Event) => { if (!ref.current?.contains(e.target as Node)) onClose(); };
    const off = () => onClose();
    document.addEventListener("mousedown", away, true);
    window.addEventListener("blur", off);
    window.addEventListener("resize", off);
    return () => { document.removeEventListener("mousedown", away, true); window.removeEventListener("blur", off); window.removeEventListener("resize", off); };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);
  const onKeyDown = (e: React.KeyboardEvent) => {
    const bs = buttons();
    const i = bs.indexOf(document.activeElement as HTMLButtonElement);
    const go = (n: number) => { e.preventDefault(); bs[(n + bs.length) % bs.length]?.focus(); };
    if (e.key === "ArrowDown") go(i + 1);
    else if (e.key === "ArrowUp") go(i < 0 ? bs.length - 1 : i - 1);
    else if (e.key === "Home") go(0);
    else if (e.key === "End") go(bs.length - 1);
    else if (e.key === "Escape") { e.preventDefault(); e.stopPropagation(); close(true); }
    else if (e.key === "Tab") { e.preventDefault(); close(true); }
  };
  // Keep it on screen: the menu is about 200 px wide and 40 px a row.
  const left = Math.max(4, Math.min(at.x, (typeof window === "undefined" ? 1200 : window.innerWidth) - 212));
  return (
    <div ref={ref} className="v-popmenu" role="menu" aria-label={label} style={{ left, top: at.y }} onKeyDown={onKeyDown}>
      {items.map((it) => (
        <button key={it.id} type="button" role="menuitem" disabled={it.disabled} title={it.disabled ? it.why : undefined}
          className={it.danger ? "v-popmenu__item v-popmenu__item--danger" : "v-popmenu__item"}
          onClick={() => { onClose(); it.run(); }}>
          {it.label}
        </button>
      ))}
    </div>
  );
}
