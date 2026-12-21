import type { AccessUpdate, ActivityEvent, ThemeChoice } from "./types";

export const ACCESS_UPDATE_CHUNK_SIZE = 200;

export function chunkAccessUpdates(
  updates: AccessUpdate[],
  size = ACCESS_UPDATE_CHUNK_SIZE,
): AccessUpdate[][] {
  const chunks: AccessUpdate[][] = [];
  for (let index = 0; index < updates.length; index += size) {
    chunks.push(updates.slice(index, index + size));
  }
  return chunks;
}

export function shortId(id: string): string {
  return id.length > 12 ? id.slice(0, 8) + "…" : id;
}

export function keyStatus(key: { revoked: boolean; expires_at: number | null }, now: number): "active" | "expired" | "revoked" {
  if (key.revoked) return "revoked";
  if (key.expires_at === null) return "active";
  return key.expires_at <= now ? "expired" : "active";
}

export function formatUtc(seconds: number | null): string {
  if (seconds === null || seconds <= 0) return "Never";
  return new Date(seconds * 1000).toISOString().slice(0, 19).replace("T", " ") + " UTC";
}

export function formatShortDate(seconds: number | null): string {
  if (seconds === null || seconds <= 0) return "Never";
  const date = new Date(seconds * 1000);
  return date.toISOString().slice(0, 10);
}

export function formatRelative(seconds: number | null, now: number): string {
  if (seconds === null || seconds <= 0) return "Never";
  const diff = seconds - now;
  const abs = Math.abs(diff);
  if (abs < 60) return diff >= 0 ? "in <1m" : "just now";
  if (abs < 3600) {
    const mins = Math.round(abs / 60);
    return diff >= 0 ? `in ${mins}m` : `${mins}m ago`;
  }
  if (abs < 86400) {
    const hrs = Math.round(abs / 3600);
    return diff >= 0 ? `in ${hrs}h` : `${hrs}h ago`;
  }
  const days = Math.round(abs / 86400);
  if (days <= 90) {
    return diff >= 0 ? `in ${days}d` : `${days}d ago`;
  }
  return formatShortDate(seconds);
}

const ACTION_LABELS: Record<string, string> = {
  setup: "Completed initial setup",
  login: "Signed in",
  logout: "Signed out",
  recovery: "Signed in with recovery code",
  "server.settings": "Updated server configuration",
  "account.update": "Updated admin account",
  "account.2fa.enable": "Enabled two-factor auth",
  "account.2fa.disable": "Disabled two-factor auth",
  "auth.setup": "Completed server setup",
  "auth.login": "Signed in to desktop",
  "auth.logout": "Signed out of desktop",
  "account.password": "Changed password",
  "account.key_create": "Created API key",
  "account.key_revoke": "Revoked API key",
  "workspace.create": "Created workspace",
  "workspace.rename": "Renamed workspace",
  "workspace.default_role": "Changed default workspace access",
  "workspace.archive": "Archived workspace",
  "workspace.restore": "Restored workspace",
  "member.create": "Added member",
  "member.bulk_create": "Bulk-added members",
  "member.rename": "Renamed member",
  "member.email": "Updated member email",
  "member.reset_password": "Reset member password",
  "member.disable": "Disabled member",
  "member.enable": "Enabled member",
  "access.invite": "Invited member to workspace",
  "access.default": "Set workspace access to default",
  "access.editor": "Granted Editor access",
  "access.viewer": "Granted Viewer access",
  "access.remove": "Removed workspace access",
  "key.issue": "Issued API key",
  "key.replace": "Replaced API key",
  "key.revoke": "Revoked API key",
  "item.create": "Created request or folder",
  "item.update": "Updated request or folder",
  "item.delete": "Deleted request or folder",
  "item.restore": "Restored request or folder",
};

export function describeActivity(event: ActivityEvent, names: Map<string, string>) {
  const label = ACTION_LABELS[event.action] ?? event.action;
  const parts = event.target.split(" ").filter(Boolean);
  const resolved = parts
    .filter(part => part !== "replaces" && part !== "admin" && part !== "server")
    .map(part => names.get(part) ?? shortId(part));
  const actorName = names.get(event.actor) ?? event.actor;
  return {
    label,
    actorName,
    targetSummary: resolved.length ? resolved.join(" · ") : event.target,
  };
}

export async function copyText(text: string): Promise<boolean> {
  try {
    await navigator.clipboard.writeText(text);
    return true;
  } catch {
    return false;
  }
}

const THEME_KEY = "aether_admin_theme";

export function loadTheme(): ThemeChoice {
  try {
    const stored = localStorage.getItem(THEME_KEY);
    if (stored === "dark" || stored === "light" || stored === "system") return stored;
  } catch {
    // Ignore storage unavailability in restricted contexts.
  }
  return "system";
}

export function applyTheme(theme: ThemeChoice): void {
  if (theme === "system") {
    document.documentElement.removeAttribute("data-theme");
  } else {
    document.documentElement.setAttribute("data-theme", theme);
  }
  try {
    if (theme === "system") localStorage.removeItem(THEME_KEY);
    else localStorage.setItem(THEME_KEY, theme);
  } catch {
    // Ignore storage unavailability.
  }
}
