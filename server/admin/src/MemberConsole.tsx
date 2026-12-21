import { useCallback, useEffect, useState } from "react";
import { FolderClosed, KeyRound, LogOut, RefreshCw, User, X } from "lucide-react";
import * as api from "./api";
import { MemberAccountPage } from "./pages/MemberAccountPage";
import { MemberKeysPage } from "./pages/MemberKeysPage";
import { MemberWorkspacesPage } from "./pages/MemberWorkspacesPage";
import type { MemberPageId, MemberState, Session, ThemeChoice } from "./types";

const MEMBER_NAV_ITEMS: {
  id: MemberPageId;
  label: string;
  icon: typeof FolderClosed;
}[] = [
  { id: "workspaces", label: "Workspaces", icon: FolderClosed },
  { id: "keys", label: "API keys", icon: KeyRound },
  { id: "account", label: "Account", icon: User },
];

interface Props {
  session: Session;
  notice: string;
  toast: string;
  onNotice: (message: string) => void;
  onToast: (message: string) => void;
  sessionBusy: boolean;
  onLogout: () => Promise<void>;
  onRefreshSession: (message?: string) => Promise<void>;
  theme: ThemeChoice;
  onThemeChange: (next: ThemeChoice) => void;
}

export function MemberConsole({
  session,
  notice,
  toast,
  onNotice,
  onToast,
  sessionBusy,
  onLogout,
  onRefreshSession,
  theme,
  onThemeChange,
}: Props) {
  const [state, setState] = useState<MemberState>();
  const [page, setPage] = useState<MemberPageId>("workspaces");
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState("");
  const [now, setNow] = useState(() => Math.floor(Date.now() / 1000));

  useEffect(() => {
    if (!toast) return;
    const timer = window.setTimeout(() => onToast(""), 4500);
    return () => window.clearTimeout(timer);
  }, [toast, onToast]);

  const refresh = useCallback(
    async (toastMessage?: string) => {
      setLoading(true);
      setError("");
      try {
        const next = await api.getMemberState();
        setState(next);
        setNow(Math.floor(Date.now() / 1000));
        if (toastMessage) onToast(toastMessage);
      } catch (err) {
        const msg = api.errorMessage(err);
        setError(msg);
        if (api.isSessionExpired(err)) {
          await onRefreshSession(msg);
        }
      } finally {
        setLoading(false);
      }
    },
    [onRefreshSession, onToast],
  );

  useEffect(() => {
    void refresh();
    const timer = window.setInterval(() => setNow(Math.floor(Date.now() / 1000)), 15_000);
    return () => window.clearInterval(timer);
  }, [refresh, session.csrf]);

  const activePage = MEMBER_NAV_ITEMS.some(item => item.id === page) ? page : "workspaces";
  const memberName = state?.member.name ?? session.display_name ?? session.username;
  const serverName = state?.server.name ?? session.server_name;

  return (
    <div className="app-shell">
      <a className="skip-link" href="#main-content">
        Skip to content
      </a>

      <aside className="sidebar" aria-label="Account console">
        <div className="sidebar-brand">
          <img src="/admin/aether.svg" width={28} height={28} alt="" />
          <div className="sidebar-brand-text">
            <strong>{serverName}</strong>
            <span className="mono-subtle">{location.host}</span>
          </div>
        </div>

        <nav className="sidebar-nav">
          {MEMBER_NAV_ITEMS.map(item => {
            const Icon = item.icon;
            const active = activePage === item.id;
            return (
              <button
                key={item.id}
                type="button"
                className={active ? "nav-item nav-active" : "nav-item"}
                aria-current={active ? "page" : undefined}
                onClick={() => setPage(item.id)}
              >
                <Icon size={16} aria-hidden />
                <span>{item.label}</span>
              </button>
            );
          })}
        </nav>

        <div className="sidebar-footer">
          <div className="sidebar-user">
            <span className="user-avatar" aria-hidden>
              {(memberName || "?").slice(0, 1).toUpperCase()}
            </span>
            <div className="sidebar-user-meta">
              <strong>{memberName}</strong>
              <span className="muted-text">Member</span>
            </div>
          </div>
          <div className="sidebar-footer-actions">
            <button
              type="button"
              className="btn btn-sm btn-ghost"
              disabled={loading || sessionBusy}
              onClick={() => void refresh()}
              title="Refresh data"
            >
              <RefreshCw size={14} className={loading ? "spin" : undefined} aria-hidden />
              Refresh
            </button>
            <button
              type="button"
              className="btn btn-sm btn-ghost"
              disabled={sessionBusy}
              onClick={() => void onLogout()}
            >
              <LogOut size={14} aria-hidden />
              Sign out
            </button>
          </div>
        </div>
      </aside>

      <main id="main-content" tabIndex={-1} className="main-area">
        {notice && (
          <div className="banner alert" role="alert">
            <span>{notice}</span>
            <button
              type="button"
              className="icon-btn"
              aria-label="Dismiss"
              onClick={() => onNotice("")}
            >
              <X size={14} aria-hidden />
            </button>
          </div>
        )}

        {toast && (
          <div className="banner toast" role="status">
            <span>{toast}</span>
            <button
              type="button"
              className="icon-btn"
              aria-label="Dismiss"
              onClick={() => onToast("")}
            >
              <X size={14} aria-hidden />
            </button>
          </div>
        )}

        {error && !state && (
          <div className="empty-card stack">
            <p className="alert" role="alert">
              {error}
            </p>
            <button type="button" className="btn btn-primary" onClick={() => void refresh()}>
              Retry
            </button>
          </div>
        )}

        {loading && !state && (
          <p className="muted-text" role="status">
            Loading your account…
          </p>
        )}

        {state && (
          <>
            {activePage === "workspaces" && (
              <MemberWorkspacesPage
                state={state}
                csrf={session.csrf}
                onRefresh={refresh}
                onExpired={onRefreshSession}
              />
            )}
            {activePage === "keys" && (
              <MemberKeysPage
                state={state}
                csrf={session.csrf}
                now={now}
                onRefresh={refresh}
                onExpired={onRefreshSession}
              />
            )}
            {activePage === "account" && (
              <MemberAccountPage
                state={state}
                csrf={session.csrf}
                theme={theme}
                onThemeChange={onThemeChange}
                onPasswordChanged={async () => {
                  await onRefreshSession();
                  onToast("Password updated.");
                }}
                onExpired={onRefreshSession}
              />
            )}
          </>
        )}
      </main>
    </div>
  );
}
