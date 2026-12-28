import { useEffect, useState } from "react";
import { steamGameAllow, steamGamesList, type SteamGame, type SteamLibrary } from "../host";
import { Dialog } from "./Dialog";

export function SteamGames({ onClose }: { onClose: () => void }) {
  const [library, setLibrary] = useState<SteamLibrary | null>(null);
  const [query, setQuery] = useState("");
  const [revision, setRevision] = useState(0);
  const [loading, setLoading] = useState(true);
  const [saving, setSaving] = useState<number | null>(null);
  const [error, setError] = useState("");
  const [message, setMessage] = useState("");

  useEffect(() => {
    let active = true;
    setLoading(true);
    setError("");
    steamGamesList().then(
      result => { if (active) setLibrary(result); },
      reason => {
        if (!active) return;
        setLibrary(null);
        setError(String(reason));
      },
    ).finally(() => { if (active) setLoading(false); });
    return () => { active = false; };
  }, [revision]);

  async function change(game: SteamGame) {
    setSaving(game.appId);
    setError("");
    setMessage("");
    try {
      await steamGameAllow(game.appId, !game.allowed);
      setLibrary(current => current && ({
        ...current,
        games: current.games.flatMap(item => {
          if (item.appId !== game.appId) return [item];
          return item.name == null ? [] : [{ ...item, allowed: !game.allowed }];
        }),
      }));
      setMessage(`${game.allowed ? "已撤销" : "已允许"} · ${game.name ?? game.appId}`);
    } catch (reason) {
      setError(`${String(reason)}。请刷新核对当前授权。`);
    } finally {
      setSaving(null);
    }
  }

  const filter = query.trim().toLowerCase();
  const games = library?.games.filter(game => !filter ||
    game.name?.toLowerCase().includes(filter) || String(game.appId).includes(filter));
  const disabled = loading || saving != null;
  return (
    <Dialog title="Steam 游戏启动" onCancel={onClose} locked={saving != null}>
      <p className="muted">所有已配对设备都能请求启动允许的游戏。更改从下次请求生效，撤销不会关闭正在运行的游戏。</p>
      <div className="steam-search">
        <input type="search" className="field-input" aria-label="查找 Steam 游戏" placeholder="游戏名称或 AppID"
          value={query} onChange={e => setQuery(e.target.value)} />
        <button type="button" className="btn sm" disabled={disabled}
          onClick={() => { setMessage(""); setRevision(value => value + 1); }}>刷新</button>
      </div>
      {error && <p role="alert" className="err">{error}</p>}
      {library?.warning && <p className="muted">{library.warning}</p>}
      {loading ? <p role="status">正在读取本机 Steam 游戏…</p> : games && <>
        <p role="status" className="muted steam-status">
          {message || `已允许 ${library?.games.filter(game => game.allowed).length} 款`}
        </p>
        {games.length ? <ul className="steam-games">
          {games.map(game => (
            <li key={game.appId}>
              <div>
                <div>{game.name ?? "安装位置不可用"}</div>
                <div className="faint">AppID {game.appId}{game.allowed ? " · 已允许" : ""}</div>
              </div>
              <button type="button" className="btn sm" disabled={disabled}
                aria-label={`${game.allowed ? "撤销" : "允许"} ${game.name ?? ""} AppID ${game.appId}`}
                onClick={() => void change(game)}>
                {saving === game.appId ? "保存中…" : game.allowed ? "撤销" : "允许"}
              </button>
            </li>
          ))}
        </ul> : <p className="muted">{filter ? "未找到匹配的游戏" : "请先在 Steam 安装游戏，再刷新列表。"}</p>}
      </>}
    </Dialog>
  );
}
