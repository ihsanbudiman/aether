import { useEffect, useState, type FormEvent } from "react";
import * as api from "../api";
import type { AdminState, IssuedKey, Member } from "../types";
import { formatUtc, keyStatus } from "../utils";
import { CopyButton } from "./CopyButton";
import { Modal } from "./Modal";

const PRESETS: { days: number | null; label: string }[] = [
  { days: 7, label: "7 days" },
  { days: 30, label: "30 days" },
  { days: 90, label: "90 days" },
  { days: 365, label: "1 year" },
  { days: null, label: "No expiry" },
];

interface Props {
  state: AdminState;
  csrf: string;
  now: number;
  initialMember?: Member;
  onClose: (issued: boolean) => void;
  onExpired: (message: string) => Promise<void>;
}

export function KeyModal({ state, csrf, now, initialMember, onClose, onExpired }: Props) {
  const eligible = state.members.filter(m => !m.disabled);
  const [memberId, setMemberId] = useState(
    initialMember?.id ?? (eligible.length === 1 ? eligible[0].id : ""),
  );
  const [noExpiry, setNoExpiry] = useState(false);
  const [days, setDays] = useState("90");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [issued, setIssued] = useState<IssuedKey>();

  const member = state.members.find(m => m.id === memberId);
  const activeKeys = state.keys.filter(
    k =>
      k.member_id === memberId &&
      (k.kind ?? "api_key") !== "session" &&
      keyStatus(k, now) === "active",
  );
  const memberWorkspaces = state.memberships
    .filter(m => m.member_id === memberId)
    .map(m => ({
      role: m.role,
      workspace: state.workspaces.find(w => w.id === m.workspace_id),
    }));

  const parsedDays = Number(days);
  const validDays = noExpiry || (Number.isInteger(parsedDays) && parsedDays >= 1 && parsedDays <= 365);
  const blocked = !member || member.disabled || activeKeys.length >= 2 || !validDays;
  const serverUrl = state.server.public_url || location.origin;

  useEffect(() => {
    if (!issued) return;
    const timer = window.setTimeout(() => onClose(true), 5 * 60_000);
    return () => window.clearTimeout(timer);
  }, [issued, onClose]);

  async function handleSubmit(event: FormEvent) {
    event.preventDefault();
    if (busy || blocked) return;
    setBusy(true);
    setError("");
    try {
      const result = await api.issueKey(csrf, memberId, noExpiry ? null : parsedDays);
      setIssued(result);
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

  if (issued) {
    const shareText = `Server URL: ${serverUrl}\nAPI Key: ${issued.key}`;
    return (
      <Modal
        title={`API key ready for ${member?.name ?? "member"}`}
        subtitle="Share both values privately so they can connect Aether Desktop."
        onClose={() => onClose(true)}
      >
        <div className="stack">
          <div className="copy-field">
            <span className="field-label">Server URL</span>
            <div className="copy-row">
              <code>{serverUrl}</code>
              <CopyButton value={serverUrl} />
            </div>
          </div>

          <div className="copy-field">
            <span className="field-label">Personal API key</span>
            <div className="copy-row">
              <code className="secret-value">{issued.key}</code>
              <CopyButton value={issued.key} variant="primary" />
            </div>
          </div>

          <p className="callout callout-warn">
            This key is shown only once. Copy it now — this dialog clears automatically after 5
            minutes.
          </p>

          <div className="modal-footer">
            <CopyButton value={shareText} label="Copy both" copiedLabel="Copied both" />
            <button type="button" className="btn btn-primary" onClick={() => onClose(true)}>
              Done
            </button>
          </div>
        </div>
      </Modal>
    );
  }

  return (
    <Modal
      title={activeKeys.length ? "Replace API key" : "Issue API key"}
      subtitle="A personal API key connects Aether Desktop to all workspaces assigned to this member."
      busy={busy}
      onClose={() => onClose(false)}
    >
      <form className="stack" onSubmit={handleSubmit}>
        <label className="field">
          <span className="field-label">Member</span>
          <select
            required
            value={memberId}
            disabled={busy || Boolean(initialMember)}
            onChange={event => setMemberId(event.target.value)}
          >
            <option value="">Select a member…</option>
            {eligible.map(m => (
              <option key={m.id} value={m.id}>
                {m.name}
              </option>
            ))}
          </select>
        </label>

        {member && (
          <>
            <div className="field">
              <span className="field-label">Workspace access</span>
              {memberWorkspaces.length ? (
                <div className="pill-row">
                  {memberWorkspaces.map(({ workspace, role }) => (
                    <span key={workspace?.id ?? role} className="pill">
                      {workspace?.name ?? "Workspace"}
                      <span className="pill-meta">
                        {role === "viewer" || role === "editor"
                          ? role === "editor"
                            ? "Editor"
                            : "Viewer"
                          : workspace?.default_role === "editor"
                            ? "Editor"
                            : "Viewer"}
                      </span>
                    </span>
                  ))}
                </div>
              ) : (
                <p className="hint">No workspaces assigned yet. You can assign access anytime.</p>
              )}
            </div>

            {activeKeys.length >= 2 && (
              <p className="callout callout-danger">
                This member already has two active keys. Revoke one before issuing another.
              </p>
            )}

            {activeKeys.length === 1 && (
              <p className="callout callout-warn">
                The existing key will remain valid for 15 minutes during handover so they can switch
                without interruption.
              </p>
            )}

            <div className="field">
              <span className="field-label">Lifetime</span>
              <div className="preset-row">
                {PRESETS.map(preset => {
                  const selected =
                    preset.days === null ? noExpiry : !noExpiry && parsedDays === preset.days;
                  return (
                    <button
                      key={preset.label}
                      type="button"
                      className={selected ? "btn btn-sm btn-selected" : "btn btn-sm"}
                      aria-pressed={selected}
                      disabled={busy}
                      onClick={() => {
                        if (preset.days === null) {
                          setNoExpiry(true);
                        } else {
                          setNoExpiry(false);
                          setDays(String(preset.days));
                        }
                      }}
                    >
                      {preset.label}
                    </button>
                  );
                })}
              </div>
              <label className="inline-days">
                <span>Custom days (1–365)</span>
                <input
                  type="number"
                  required={!noExpiry}
                  min={1}
                  max={365}
                  step={1}
                  disabled={busy}
                  placeholder="No expiry"
                  value={noExpiry ? "" : days}
                  onChange={event => {
                    const value = event.target.value;
                    if (!value) {
                      setNoExpiry(true);
                      setDays("");
                    } else {
                      setNoExpiry(false);
                      setDays(value);
                    }
                  }}
                />
              </label>
              {noExpiry ? (
                <p className="hint">Never expires. You can revoke this key anytime.</p>
              ) : (
                validDays && (
                  <p className="hint">Expires around {formatUtc(now + parsedDays * 86400)}</p>
                )
              )}
            </div>
          </>
        )}

        {error && (
          <p className="alert" role="alert">
            {error}
          </p>
        )}

        <div className="modal-footer">
          <button type="button" className="btn" disabled={busy} onClick={() => onClose(false)}>
            Cancel
          </button>
          <button type="submit" className="btn btn-primary" disabled={busy || blocked}>
            {busy ? "Issuing…" : activeKeys.length ? "Replace API key" : "Issue API key"}
          </button>
        </div>
      </form>
    </Modal>
  );
}
