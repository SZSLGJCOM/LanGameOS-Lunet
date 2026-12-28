import { useEffect, useRef, type ReactNode } from "react";
import { Activity, MonitorPlay, SlidersHorizontal } from "lucide-react";
import { WindowBar } from "./WindowBar";

const pages = {
  overview: { icon: MonitorPlay, label: "串流" },
  settings: { icon: SlidersHorizontal, label: "设置" },
  diagnostics: { icon: Activity, label: "诊断" },
};

export type NavId = keyof typeof pages;

export function AppShell({ nav, badge, children, onNavigate, busy, updateBlocked }: {
  nav: NavId;
  badge: number;
  children: ReactNode;
  onNavigate: (id: NavId) => void;
  busy: boolean;
  updateBlocked: () => string | null;
}) {
  const main = useRef<HTMLElement>(null);

  useEffect(() => {
    document.title = pages[nav].label + " · LanGameOS Lunet";
    main.current?.focus();
    main.current?.scrollTo(0, 0);
  }, [nav]);

  return (
    <div className="app-root">
      <a className="skip" href="#content">跳到主要内容</a>
      <div className="app" aria-busy={busy}>
        <WindowBar updateBlocked={updateBlocked} />
        <main className="main" id="content" tabIndex={-1} ref={main}>{children}</main>
        <nav className="nav" aria-label="主机导航">
          {(Object.keys(pages) as NavId[]).map((id) => {
            const { icon: Icon, label } = pages[id];
            return (
              <button key={id} type="button" aria-current={nav === id ? "page" : undefined}
                onClick={() => onNavigate(id)}>
                <Icon aria-hidden="true" />{label}
                {id === "overview" && badge > 0 && <span className="badge" aria-label={badge + " 个待核对请求"}>{badge}</span>}
              </button>
            );
          })}
        </nav>
      </div>
    </div>
  );
}
