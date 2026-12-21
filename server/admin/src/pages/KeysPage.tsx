import { useState } from "react";
import { KeyRound, Plus, Search, Trash2 } from "lucide-react";
import * as api from "../api";
import { CopyButton } from "../components/CopyButton";
import { KeyModal } from "../components/KeyModal";
import { Modal } from "../components/Modal";
import type { AdminState, ApiKey } from "../types";
import { formatRelative, formatUtc, keyStatus, shortId } from "../utils";

type StatusFilter = "all" | "active" | "inactive";

interface Props {
  state: AdminState;
  csrf: string;
  now: number;
  onRefresh: (toast?: string) => Promise<void>;
  onExpired: (message: string) => Promise<void>;
}

export function KeysPage({ state, csrf, now, onRefresh, onExpired }: Props) {
  const [query, setQuery] = useState("");
  const [filter, setFilter] = useState<StatusFilter>("all");
  const [issuing, setIssuing] = useState(false);
  const [revoking, setRevoking] = useState<ApiKey>();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");

  const hasEligible = state.members.some(m => !m.disabled);
  const search = query.trim().toLowerCase();

  const rows = state.keys.filter(key => {
    const status = keyStatus(key, now);
    if (filter === "active" && status !== "active") return false;
    if (filter === "inactive" && status === "active") return false;
    if (!search) return true;
    const owner = state.members.find(m => m.id === key.member_id);
    return (
      key.id.toLowerCase().includes(search) ||
      (key.label ?? "").toLowerCase().includes(search) ||
      (owner?.name.toLowerCase().includes(search) ?? false)
    );
  });

  async function handleRevoke() {
    if (!revoking || busy) return;
    setBusy(true);
    setError("");
    try {
      await api.revokeKey(csrf, revoking.id);
      setRevoking(undefined);
      await onRefresh("API key revoked.");
    } catch (err) {
      const msg = api.errorMessage(err);
      if (api.isSessionExpired(err)) {
        await onExpired(msg);
        return;
      }
      setError(msg);
    } finally {
      setBusy(false);
    }
  }

  return (
    <div className="page">
      <div className="page-header">
        <div>
          <h1>API keys</h1>
          <p className="page-subtitle">
            Users create and revoke their own API keys in Aether Desktop → Settings → Account.
            Administrators can still inspect and revoke any API key or desktop session here.
          </p>
        </div>
        <button
          type="button"
          className="btn btn-primary"
          disabled={!hasEligible}
          onClick={() => setIssuing(true)}
        >
          <Plus size={16} aria-hidden />
          Issue API key
        </button>
      </div>

      <div className="toolbar toolbar-wrap">
        <label className="search-field">
          <Search size={15} aria-hidden />
          <input
            type="search"
            aria-label="Search API keys"
            placeholder="Search by member or key ID…"
            value={query}
            onChange={event => setQuery(event.target.value)}
          />
        </label>
        <div className="segmented" role="group" aria-label="Filter keys by status">
          {(
            [
              { id: "all", label: "All" },
              { id: "active", label: "Active" },
              { id: "inactive", label: "Inactive" },
            ] as const
          ).map(tab => (
            <button
              key={tab.id}
              type="button"
              className={filter === tab.id ? "seg-btn seg-active" : "seg-btn"}
              aria-pressed={filter === tab.id}
              onClick={() => setFilter(tab.id)}
            >
              {tab.label}
            </button>
          ))}
        </div>
      </div>

      {!rows.length ? (
        <div className="empty-card" role="status">
          <KeyRound size={28} aria-hidden />
          <h2>{query || filter !== "all" ? "No matching keys" : "No API keys yet"}</h2>
          <p>
            {!hasEligible
              ? "Add an active member first before issuing an API key."
              : query || filter !== "all"
                ? "Try clearing your search or status filter."
                : "Users normally create their own keys in Settings → Account. You can still issue one here for a teammate."}
          </p>
          {hasEligible && !query && filter === "all" && (
            <button type="button" className="btn btn-primary" onClick={() => setIssuing(true)}>
              <Plus size={16} aria-hidden />
              Issue API key
            </button>
          )}
        </div>
      ) : (
        <div className="table-wrap">
          <table className="data-table" aria-label="API keys">
            <thead>
              <tr>
                <th scope="col">Member</th>
                <th scope="col">Type</th>
                <th scope="col">Key ID</th>
                <th scope="col">Status</th>
                <th scope="col">Expires</th>
                <th scope="col">Last used</th>
                <th scope="col" className="col-actions">
                  Actions
                </th>
              </tr>
            </thead>
            <tbody>
              {rows.map(key => {
                const owner = state.members.find(m => m.id === key.member_id);
                const status = keyStatus(key, now);
                return (
                  <tr key={key.id}>
                    <td data-label="Member">
                      <strong>{owner?.name ?? shortId(key.member_id)}</strong>
                    </td>
                    <td data-label="Type">
                      <span className="pill">
                        {key.kind === "session" ? "Desktop session" : "API key"}
                      </span>
                    </td>
                    <td data-label="Key ID">
                      <span className="inline-mono">
                        <code title={key.id}>{shortId(key.id)}</code>
                        <CopyButton value={key.id} label="ID" variant="ghost" />
                      </span>
                    </td>
                    <td data-label="Status">
                      <span
                        className={
                          status === "active"
                            ? "status-dot status-ok"
                            : status === "revoked"
                              ? "status-dot status-danger"
                              : "status-dot status-muted"
                        }
                      >
                        {status === "active"
                          ? "Active"
                          : status === "revoked"
                            ? "Revoked"
                            : "Expired"}
                      </span>
                    </td>
                    <td
                      data-label="Expires"
                      title={key.expires_at === null ? "Does not expire" : formatUtc(key.expires_at)}
                    >
                      {key.expires_at === null
                        ? "Never"
                        : status === "active"
                          ? formatRelative(key.expires_at, now)
                          : formatUtc(key.expires_at)}
                    </td>
                    <td data-label="Last used" title={formatUtc(key.last_used_at)}>
                      {formatRelative(key.last_used_at, now)}
                    </td>
                    <td data-label="Actions" className="col-actions">
                      {status === "active" ? (
                        <button
                          type="button"
                          className="btn btn-sm btn-danger-ghost"
                          onClick={() => {
                            setError("");
                            setRevoking(key);
                          }}
                        >
                          <Trash2 size={14} aria-hidden />
                          Revoke
                        </button>
                      ) : (
                        <span className="muted-text">—</span>
                      )}
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        </div>
      )}

      {issuing && (
        <KeyModal
          state={state}
          csrf={csrf}
          now={now}
          onClose={issued => {
            setIssuing(false);
            if (issued) void onRefresh("API key issued.");
          }}
          onExpired={onExpired}
        />
      )}

      {revoking && (
        <Modal title="Revoke API key" busy={busy} onClose={() => setRevoking(undefined)}>
          <div className="stack">
            <p>
              Revoke key <code>{shortId(revoking.id)}</code> for{" "}
              <strong>
                {state.members.find(m => m.id === revoking.member_id)?.name ?? revoking.member_id}
              </strong>
              ? It will stop working immediately and cannot be restored.
            </p>
            {error && (
              <p className="alert" role="alert">
                {error}
              </p>
            )}
            <div className="modal-footer">
              <button
                type="button"
                className="btn"
                disabled={busy}
                onClick={() => setRevoking(undefined)}
              >
                Cancel
              </button>
              <button
                type="button"
                className="btn btn-danger"
                disabled={busy}
                onClick={handleRevoke}
              >
                {busy ? "Revoking…" : "Revoke API key"}
              </button>
            </div>
          </div>
        </Modal>
      )}
    </div>
  );
}
