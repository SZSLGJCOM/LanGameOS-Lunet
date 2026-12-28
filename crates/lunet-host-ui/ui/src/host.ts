import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import type { ClientView, HostStatusSnapshot, LogTail, ReadyInfo } from "./types/lunet-host-schema";
import type { SettingsFailure, SettingsSetResult, SettingsView } from "./types/settings-edit-api";

export type HostRunState = "running" | "unresponsive" | "stopped";

export interface PairingQr {
  side: number;
  modules: string;
}

export interface PendingPairing {
  requestId: string;
  clientName: string;
  code: string;
  approved: boolean;
  clientFingerprint?: string;
}

export interface UiSnapshot {
  version: number;
  writtenUnixMs: number;
  heartbeatMs: number;
  status: HostStatusSnapshot;
  ready: ReadyInfo | null;
  pairingUri: string | null;
  pendingPairings: PendingPairing[];
  activeReceivers: string[];
  trustedClients: number | null;
}

export interface HostView {
  host: HostRunState;
  computerName: string | null;
  stateDir: string;
  snapshot: UiSnapshot | null;
  snapshotAgeMs: number | null;
  pairingQr: PairingQr | null;
}

export interface CommandResult<T = unknown> {
  ok: boolean;
  value: T;
}

type SettingsResult<T> = { ok: true; value: T } | { ok: false; value: SettingsFailure | string };

// Offline settings commands take host.lock. A concurrent command can mistake that
// short-lived lock for a running host and wait for a reply that will never come.
let stateReady = Promise.resolve();
function stateRequest<T>(command: string, args?: Record<string, unknown>): Promise<T> {
  const result = stateReady.then(() => invoke<T>(command, args));
  stateReady = result.then(() => {}, () => {});
  return result;
}

export function snapshotGet(): Promise<HostView> {
  return invoke("snapshot_get");
}

export function onSnapshot(handler: (view: HostView) => void): Promise<UnlistenFn> {
  return listen<HostView>("snapshot", (event) => handler(event.payload));
}

export function onNavigate(handler: (page: string) => void): Promise<UnlistenFn> {
  return listen<string>("navigate", (event) => handler(event.payload));
}

export function clientsList(): Promise<{ clients: ClientView[] }> {
  return stateRequest("clients_list");
}

export interface SteamGame {
  appId: number;
  name: string | null;
  allowed: boolean;
}

export interface SteamLibrary {
  games: SteamGame[];
  warning: string | null;
}

export function steamGamesList(): Promise<SteamLibrary> {
  return stateRequest("steam_games_list");
}

export function steamGameAllow(appId: number, allowed: boolean): Promise<void> {
  return stateRequest("steam_game_allow", { appId, allowed });
}

export function pairingApprove(requestId: string): Promise<CommandResult> {
  return invoke("pairing_approve", { requestId });
}

export function pairingReject(requestId: string): Promise<CommandResult> {
  return invoke("pairing_reject", { requestId });
}

export function pairingCopy(): Promise<void> {
  return invoke("pairing_copy");
}

export function folderOpen(): Promise<void> {
  return invoke("folder_open");
}

export function sessionDisconnect(fingerprint: string): Promise<CommandResult> {
  return invoke("session_disconnect", { fingerprint });
}

export function deviceRevoke(fingerprint: string): Promise<CommandResult> {
  return invoke("device_revoke", { fingerprint });
}

export function settingsGet(): Promise<SettingsResult<SettingsView>> {
  return stateRequest("settings_get");
}

export function settingsSet(revision: number, values: Record<string, unknown>): Promise<SettingsResult<SettingsSetResult>> {
  return stateRequest("settings_set", { revision, values });
}

export function settingsMigrate(action: "preview" | "apply" | "undo" | "resume", revision?: number, sha256?: string): Promise<CommandResult> {
  return stateRequest("settings_migrate", { action, revision, sha256 });
}

export function autostartSet(enabled: boolean): Promise<CommandResult> {
  return stateRequest("autostart_set", { enabled });
}

export function hostStart(): Promise<CommandResult> {
  return stateRequest("host_start");
}

export function hostStop(): Promise<CommandResult> {
  return invoke("host_stop");
}

export function hostRestart(): Promise<CommandResult> {
  return stateRequest("host_restart");
}

export function diagTailLog(lines = 200): Promise<CommandResult<LogTail | string>> {
  return invoke("diag_tail_log", { lines });
}

export function windowOpenApproval(requestId: string): Promise<void> {
  return invoke("window_open_approval", { requestId });
}

export function resultMessage(result: CommandResult): string {
  const value = result.value;
  if (typeof value === "string") return value;
  if (value && typeof value === "object" && "errors" in value) {
    const errors = (value as { errors?: { message?: string }[] }).errors;
    if (errors?.length) return errors.map((item) => item.message ?? "").filter(Boolean).join("；");
  }
  return result.ok ? "完成" : "操作失败";
}
