import { useEffect, useState } from "react";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { Maximize, Minimize, Minus, X } from "lucide-react";
import symbol from "../../../icons/icon.png";
import { HostUpdate } from "./HostUpdate";

export function WindowBar({ approval = false, busy = false, updateBlocked }: {
  approval?: boolean;
  busy?: boolean;
  updateBlocked?: () => string | null;
}) {
  const [maximized, setMaximized] = useState(false);
  const [error, setError] = useState<string>();

  useEffect(() => {
    if (approval) return;
    const current = getCurrentWindow();
    let disposed = false;
    const sync = () => {
      void current.isMaximized().then((value) => {
        if (!disposed) setMaximized(value);
      }).catch((reason) => {
        if (!disposed) setError(String(reason));
      });
    };
    sync();
    window.addEventListener("resize", sync);
    return () => {
      disposed = true;
      window.removeEventListener("resize", sync);
    };
  }, [approval]);

  const action = (command: "minimize" | "toggleMaximize" | "close") => {
    void getCurrentWindow()[command]().catch((reason) => setError(String(reason)));
  };

  return (
    <header className={approval ? "topbar compact" : "topbar"} data-tauri-drag-region="deep">
      <div className="brand">
        <img src={symbol} alt="" draggable={false} />
        <span>LanGameOS <span className="product">Lunet</span></span>
      </div>
      {approval && <span className="muted">配对确认</span>}
      <div className="window-controls" role="group" aria-label="窗口控制" data-tauri-drag-region="false">
        {!approval && <>
          {updateBlocked && <HostUpdate blocked={updateBlocked} />}
          <button type="button" aria-label="最小化" onClick={() => action("minimize")}>
            <Minus aria-hidden="true" />
          </button>
          <button type="button" aria-label={maximized ? "还原" : "最大化"} onClick={() => action("toggleMaximize")}>
            {maximized ? <Minimize aria-hidden="true" /> : <Maximize aria-hidden="true" />}
          </button>
        </>}
        <button type="button" className="window-close" aria-label="关闭窗口" disabled={busy}
          onClick={() => action("close")}>
          <X aria-hidden="true" />
        </button>
      </div>
      {error && (
        <div className="toast" role="alert" data-tauri-drag-region="false">
          窗口操作失败。{error}
          <button className="btn sm" type="button" onClick={() => setError(undefined)}>关闭提示</button>
        </div>
      )}
    </header>
  );
}
