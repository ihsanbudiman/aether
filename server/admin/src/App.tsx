import { useCallback, useEffect, useState } from "react";
import {
  FolderClosed,
  History,
  KeyRound,
  LogOut,
  RefreshCw,
  Settings,
  Users,
  X,
} from "lucide-react";
import * as api from "./api";
import { MemberConsole } from "./MemberConsole";
import { ActivityPage } from "./pages/ActivityPage";
import { AuthPage } from "./pages/AuthPage";
import { ConfigurationPage } from "./pages/ConfigurationPage";
import { ForcePasswordChangePage } from "./pages/ForcePasswordChangePage";
import { KeysPage } from "./pages/KeysPage";
import { MembersPage } from "./pages/MembersPage";
import { WorkspacesPage } from "./pages/WorkspacesPage";
import type { AdminState, PageId, Session, ThemeChoice } from "./types";
import { applyTheme, keyStatus, loadTheme } from "./utils";

const NAV_ITEMS: { id: PageId; label: string; icon: typeof FolderClosed }[] = [
  { id: "workspaces", label: "Workspaces", icon: FolderClosed },
  { id: "members", label: "Members", icon: Users },
  { id: "keys", label: "API keys", icon: KeyRound },
  { id: "activity", label: "Activity", icon: History },
  { id: "configuration", label: "Configuration", icon: Settings },
];

export function App() {
  const [session, setSession] = useState<Session>();
  const [state, setState] = useState<AdminState>();
  const [page, setPage] = useState<PageId>("workspaces");
  const [notice, setNotice] = useState("");
  const [toast, setToast] = useState("");
  const [sessionBusy, setSessionBusy] = useState(true);
  const [stateLoading, setStateLoading] = useState(false);
  const [stateError, setStateError] = useState("");
  const [now, setNow] = useState(() => Math.floor(Date.now() / 1000));
  const [theme, setTheme] = useState<ThemeChoice>(() => loadTheme());

  useEffect(() => {
    applyTheme(theme);
  }, [theme]);

  useEffect(() => {
    if (!toast) return;
    const timer = window.setTimeout(() => setToast(""), 4500);
    return () => window.clearTimeout(timer);
  }, [toast]);

  const refreshSession = useCallback(async (alertMessage = "") => {
    setSessionBusy(true);
    try {
      const next = await api.getSession();
      setSession(next);
      setNotice(alertMessage);
      if (!next.authenticated) setState(undefined);
    } catch (err) {
      setSession(undefined);
      setState(undefined);
      setNotice(api.errorMessage(err));
    } finally {
      setSessionBusy(false);
    }
  }, []);

  const refreshState = useCallback(
    async (successToast?: string) => {
      setStateLoading(true);
      setStateError("");
      try {
        const next = await api.getState();
        setState(next);
        setNow(Math.floor(Date.now() / 1000));
        if (successToast) setToast(successToast);
      } catch (err) {
        const msg = api.errorMessage(err);
        setStateError(msg);
        if (api.isSessionExpired(err)) {
          await refreshSession(msg);
        }
      } finally {
        setStateLoading(false);
      }
    },
    [refreshSession],
  );

  useEffect(() => {
    void refreshSession();
  }, [refreshSession]);

  useEffect(() => {
    if (!session?.authenticated || session.kind !== "admin" || session.must_change_password) {
      return;
    }
    void refreshState();
    const timer = window.setInterval(() => setNow(Math.floor(Date.now() / 1000)), 15_000);
    return () => window.clearInterval(timer);
  }, [
    session?.authenticated,
    session?.kind,
    session?.must_change_password,
    session?.csrf,
    refreshState,
  ]);

  async function handleLogout() {
    if (!session || sessionBusy) return;
    setSessionBusy(true);
    setNotice("");
    try {
      await api.logout(session.csrf);
      setState(undefined);
      setToast("");
      await refreshSession();
    } catch (err) {
      if (api.isSessionExpired(err)) {
        await refreshSession(api.errorMessage(err));
      } else {
        setNotice("Sign out failed. " + api.errorMessage(err));
      }
    } finally {
      setSessionBusy(false);
    }
  }

  if (!session) {
    return (
      <div className="auth-shell">
        <div className="auth-card stack">
          {sessionBusy ? (
            <p className="muted-text" role="status">
              Connecting to Aether server…
            </p>
          ) : (
            <>
              <p className="alert" role="alert">
                {notice || "Cannot connect to the server."}
              </p>
              <button type="button" className="btn btn-primary" onClick={() => refreshSession()}>
                Retry
              </button>
            </>
          )}
        </div>
      </div>
    );
  }

  if (!session.authenticated) {
    return (
      <AuthPage
        key={`${session.csrf}:${session.setup_required}`}
        session={session}
        notice={notice}
        blocked={sessionBusy}
        onSuccess={async message => {
          if (message) setToast(message);
          await refreshSession();
        }}
        onExpired={async message => {
          await refreshSession(message);
        }}
      />
    );
  }

  if (session.must_change_password) {
    return (
      <ForcePasswordChangePage
        session={session}
        busy={sessionBusy}
        onDone={async message => {
          if (message) setToast(message);
          await refreshSession();
        }}
        onExpired={async message => {
          await refreshSession(message);
        }}
        onSignOut={handleLogout}
      />
    );
  }

  if (session.kind === "member") {
    return (
      <MemberConsole
        session={session}
        notice={notice}
        toast={toast}
        onNotice={setNotice}
        onToast={setToast}
        sessionBusy={sessionBusy}
        onLogout={handleLogout}
        onRefreshSession={refreshSession}
        theme={theme}
        onThemeChange={setTheme}
      />
    );
  }

  const serverDisplayName = state?.server.name ?? session.server_name;
  const activeWorkspaces = state?.workspaces.filter(w => !w.archived).length ?? 0;
  const activeMembers = state?.members.filter(m => !m.disabled).length ?? 0;
  const activeKeys = state?.keys.filter(k => keyStatus(k, now) === "active").length ?? 0;

  const badgeCount = (id: PageId): number | undefined => {
    if (!state) return undefined;
    if (id === "workspaces") return activeWorkspaces;
    if (id === "members") return activeMembers;
    if (id === "keys") return activeKeys;
    return undefined;
  };

  return (
    <div className="app-shell">
      <a className="skip-link" href="#main-content">
        Skip to content
      </a>

      <aside className="sidebar" aria-label="Server administration">
        <div className="sidebar-brand">
          <img src="/admin/aether.svg" width={28} height={28} alt="" />
          <div className="sidebar-brand-text">
            <strong>{serverDisplayName}</strong>
            <span className="mono-subtle">{location.host}</span>
          </div>
        </div>

        <nav className="sidebar-nav">
          {NAV_ITEMS.map(item => {
            const Icon = item.icon;
            const count = badgeCount(item.id);
            const active = page === item.id;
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
                {count !== undefined && (
                  <span className="nav-count" aria-hidden="true">
                    {count}
                  </span>
                )}
              </button>
            );
          })}
        </nav>

        <div className="sidebar-footer">
          <div className="sidebar-user">
            <span className="user-avatar" aria-hidden>
              {(state?.server.username ?? session.username).slice(0, 1).toUpperCase()}
            </span>
            <div className="sidebar-user-meta">
              <strong>{state?.server.username ?? session.username}</strong>
              <span className="muted-text">Administrator</span>
            </div>
          </div>
          <div className="sidebar-footer-actions">
            <button
              type="button"
              className="btn btn-sm btn-ghost"
              disabled={stateLoading || sessionBusy}
              onClick={() => refreshState()}
              title="Refresh data"
            >
              <RefreshCw size={14} className={stateLoading ? "spin" : undefined} aria-hidden />
              Refresh
            </button>
            <button
              type="button"
              className="btn btn-sm btn-ghost"
              disabled={sessionBusy}
              onClick={handleLogout}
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
            <button type="button" className="icon-btn" aria-label="Dismiss" onClick={() => setNotice("")}>
              <X size={14} aria-hidden />
            </button>
          </div>
        )}

        {toast && (
          <div className="banner toast" role="status">
            <span>{toast}</span>
            <button type="button" className="icon-btn" aria-label="Dismiss" onClick={() => setToast("")}>
              <X size={14} aria-hidden />
            </button>
          </div>
        )}

        {stateError && !state && (
          <div className="empty-card stack">
            <p className="alert" role="alert">
              {stateError}
            </p>
            <button type="button" className="btn btn-primary" onClick={() => refreshState()}>
              Retry
            </button>
          </div>
        )}

        {stateLoading && !state && (
          <p className="muted-text" role="status">
            Loading server data…
          </p>
        )}

        {state && (
          <>
            {page === "workspaces" && (
              <WorkspacesPage
                state={state}
                csrf={session.csrf}
                onRefresh={refreshState}
                onExpired={refreshSession}
              />
            )}
            {page === "members" && (
              <MembersPage
                state={state}
                csrf={session.csrf}
                now={now}
                onRefresh={refreshState}
                onExpired={refreshSession}
              />
            )}
            {page === "keys" && (
              <KeysPage
                state={state}
                csrf={session.csrf}
                now={now}
                onRefresh={refreshState}
                onExpired={refreshSession}
              />
            )}
            {page === "activity" && <ActivityPage state={state} />}
            {page === "configuration" && (
              <ConfigurationPage
                key={`${state.server.name}:${state.server.username}:${state.server.two_factor_enabled}`}
                state={state}
                csrf={session.csrf}
                theme={theme}
                onThemeChange={setTheme}
                onRefresh={refreshState}
                onAccountRotated={async msg => {
                  setToast(msg);
                  await refreshSession();
                }}
                onExpired={refreshSession}
              />
            )}
          </>
        )}
      </main>
    </div>
  );
}
