// The title bar's project tabs: one per project, with worker pips and the urgent state (needs you, stopped, failed).
// A tab is capped in width (the full name is its tooltip), the active tab is always scrolled into view, and "All
// projects" lists every project, including one whose tab is closed. A tab's menu (right click, the menu key, or the
// Actions button in All projects) renames, closes or removes the project.
import { useEffect, useId, useRef, useState } from "react";
import { Badge, Icon, ariaShortcut } from "../../components/ui/base";
import { S } from "../../strings";
import type { Project, ProjectSummary } from "../projects/contract";
import { manageable, useProjectActions } from "../projects/manage";
import { useProjects } from "../projects/store";
import { toHash } from "../router";
import type { Screen } from "../router";
import { PopMenu } from "./PopMenu";
import type { PopAt, PopItem } from "./PopMenu";

/** Views that make sense in any project; a worker or a campaign-specific view lands on the Director-General. */
const KEEP: ReadonlySet<Screen> = new Set(["orch", "launch", "board", "history", "files"]);
const MAX_PIPS = 6;

export function stateText(s: ProjectSummary | undefined): string {
  if (!s?.state) return "";
  return s.state === "needs_you" ? S.frame.needsYou(s.needsYou) : s.state === "stopped" ? S.frame.stopped : S.frame.failed;
}

type Open = { project: Project; at: PopAt; restore: HTMLElement | null };

export function ProjectTabs({ projects, summaries, current, view, onAdd, closed = new Set(), onCloseTab = () => {} }: {
  projects: Project[]; summaries: Map<string, ProjectSummary>; current: string | null; view: Screen; onAdd: () => void;
  /** Projects whose tab the person closed (they stay in All projects). The current project always shows. */
  closed?: ReadonlySet<string>; onCloseTab?: (id: string) => void;
}) {
  const target: Screen = KEEP.has(view) ? view : "orch";
  const P = useProjects();
  const { ask, dialogs } = useProjectActions(P);
  const [menu, setMenu] = useState<Open | null>(null);
  const [list, setList] = useState(false);
  const nav = useRef<HTMLElement>(null);
  const shown = projects.filter((p) => p.id === current || !closed.has(p.id));

  // The active tab never sits off screen: scroll the strip to it whenever it changes or the list changes.
  useEffect(() => {
    [...(nav.current?.querySelectorAll<HTMLElement>("[data-pid]") ?? [])].find((a) => a.dataset.pid === current)?.scrollIntoView?.({ block: "nearest", inline: "nearest" });
  }, [current, view, projects.length, closed]);

  const open = (p: Project, el: HTMLElement, e?: { clientX: number; clientY: number }) => {
    const r = el.getBoundingClientRect();
    const keyboard = !e || (e.clientX === 0 && e.clientY === 0);
    setMenu({ project: p, at: keyboard ? { x: r.left, y: r.bottom + 2 } : { x: e.clientX, y: e.clientY }, restore: el });
  };
  const itemsFor = (p: Project): PopItem[] => {
    const out: PopItem[] = [];
    if (manageable(p)) out.push({ id: "rename", label: S.projects.rename, run: () => ask({ kind: "rename", project: p }) });
    const last = shown.length <= 1 && shown.some((t) => t.id === p.id);
    out.push({ id: "close", label: S.projects.closeTab, run: () => onCloseTab(p.id), disabled: last, why: S.projects.closeTabLast });
    if (manageable(p)) out.push({ id: "remove", label: S.projects.remove, danger: true, run: () => ask({ kind: "remove", project: p }) });
    return out;
  };

  return (
    <>
      <nav ref={nav} className="v-ptabs" aria-label={S.frame.projects}>
        {shown.map((p) => {
          const s = summaries.get(p.id);
          const state = stateText(s);
          const i = projects.indexOf(p);
          return (
            <a key={p.id} data-pid={p.id} href={toHash(target, {}, p.id)} className={p.bucket ? "v-ptab v-ptab--bucket" : "v-ptab"}
              aria-current={p.id === current && view !== "settings" ? "page" : undefined}
              aria-label={S.frame.tabName(p.name, state)} title={S.frame.tabTitle(p.name, p.root, S.projects.unsortedHint)}
              aria-keyshortcuts={i < 9 ? ariaShortcut(["⌘", String(i + 1)]) : undefined}
              onContextMenu={(e) => { e.preventDefault(); open(p, e.currentTarget, e); }}
              onKeyDown={(e) => { if (e.key === "ContextMenu" || (e.shiftKey && e.key === "F10")) { e.preventDefault(); open(p, e.currentTarget); } }}>
              <span className="v-pmark" aria-hidden="true">{p.bucket ? "·" : p.name.slice(0, 1).toUpperCase()}</span>
              <span className="v-ptab__name">{p.name}</span>
              {s && s.pips.length > 0 && (
                <span className="v-pips" aria-hidden="true">
                  {s.pips.slice(0, MAX_PIPS).map((k, j) => <i key={j} className={`v-status--${k}`} />)}
                </span>
              )}
              {s?.state === "needs_you" && <Badge status="warning" className="v-ptab__pill">{state}</Badge>}
              {(s?.state === "stopped" || s?.state === "failed") && <span className={`v-ptab__state v-status--${s.state === "stopped" ? "blocked" : "failed"}`}>{state}</span>}
            </a>
          );
        })}
      </nav>
      {projects.length > 1 && <AllProjects projects={projects} summaries={summaries} closed={closed} current={current} target={target} open={list} setOpen={setList}
        onActions={(p, el) => { setList(false); open(p, el); }} />}
      <button type="button" className="v-icon-btn" aria-label={S.frame.addProject} title={S.frame.addProjectHint} onClick={onAdd}>
        <Icon name="plus" />
      </button>
      {menu && <PopMenu label={S.projects.actionsFor(menu.project.name)} at={menu.at} items={itemsFor(menu.project)} restore={menu.restore} onClose={() => setMenu(null)} />}
      {dialogs}
    </>
  );
}

/** "All projects": every project, in order, with its state. Reachable from the keyboard: Tab to the button, Enter to open,
 *  arrows to move between the projects, Enter to go there, Esc to close. Each row has an Actions button for the same menu. */
function AllProjects({ projects, summaries, closed, current, target, open, setOpen, onActions }: {
  projects: Project[]; summaries: Map<string, ProjectSummary>; closed: ReadonlySet<string>; current: string | null; target: Screen;
  open: boolean; setOpen: (b: boolean) => void; onActions: (p: Project, el: HTMLElement) => void;
}) {
  const id = useId();
  const root = useRef<HTMLDivElement>(null);
  const btn = useRef<HTMLButtonElement>(null);
  useEffect(() => {
    if (!open) return;
    root.current?.querySelector<HTMLElement>("a.v-all__link")?.focus();
    const away = (e: MouseEvent) => { if (!root.current?.contains(e.target as Node)) setOpen(false); };
    document.addEventListener("mousedown", away, true);
    return () => document.removeEventListener("mousedown", away, true);
  }, [open, setOpen]);
  const onKeyDown = (e: React.KeyboardEvent) => {
    if (e.key === "Escape") { e.preventDefault(); e.stopPropagation(); setOpen(false); btn.current?.focus(); return; }
    if (e.key !== "ArrowDown" && e.key !== "ArrowUp") return;
    const links = [...(root.current?.querySelectorAll<HTMLElement>("a.v-all__link") ?? [])];
    const at = links.indexOf((document.activeElement as HTMLElement)?.closest?.("li")?.querySelector("a.v-all__link") as HTMLElement);
    e.preventDefault();
    links[(at + (e.key === "ArrowDown" ? 1 : -1) + links.length) % links.length]?.focus();
  };
  return (
    <div className="v-all" ref={root} onKeyDown={onKeyDown}>
      <button ref={btn} type="button" className="v-icon-btn" aria-label={S.projects.all} title={S.projects.allHint} aria-expanded={open} aria-controls={id} aria-haspopup="true" onClick={() => setOpen(!open)}>
        <Icon name="chevronDown" />
      </button>
      {open && (
        <ul id={id} className="v-all__list" aria-label={S.projects.all}>
          {projects.map((p) => {
            const state = stateText(summaries.get(p.id));
            return (
              <li key={p.id} className="v-all__row">
                <a className="v-all__link" href={toHash(target, {}, p.id)} aria-current={p.id === current ? "page" : undefined} onClick={() => setOpen(false)}
                  title={S.frame.tabTitle(p.name, p.root, S.projects.unsortedHint)}>
                  <span className="v-all__name">{p.name}</span>
                  {state && <span className="v-all__state">{state}</span>}
                  {closed.has(p.id) && p.id !== current && <span className="v-all__state">{S.projects.closedMark}</span>}
                </a>
                <button type="button" className="v-icon-btn v-all__act" aria-label={S.projects.actionsFor(p.name)} aria-haspopup="menu" onClick={(e) => onActions(p, e.currentTarget)}>
                  <Icon name="chevron" />
                </button>
              </li>
            );
          })}
        </ul>
      )}
    </div>
  );
}
