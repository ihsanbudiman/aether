import { useCallback, useEffect, useState, type FormEvent } from "react";
import * as api from "../api";
import type {
  MemberAssignment,
  MemberState,
  WorkspaceAccess,
  WorkspaceAccessMember,
} from "../types";
import { Modal } from "./Modal";

type AccessChoice = "viewer" | "editor";
type RoleChoice = "none" | AccessChoice;

interface Props {
  state: MemberState;
  csrf: string;
  workspace: MemberAssignment;
  onClose: () => void;
  onSaved: (message: string) => Promise<void>;
  onExpired: (message: string) => Promise<void>;
}

function sortMembers(members: WorkspaceAccessMember[]): WorkspaceAccessMember[] {
  return [...members].sort((a, b) => a.name.localeCompare(b.name) || a.member_id.localeCompare(b.member_id));
}

export function MemberAccessModal({
  csrf,
  workspace,
  onClose,
  onSaved,
  onExpired,
}: Props) {
  const [access, setAccess] = useState<WorkspaceAccess>();
  const [loading, setLoading] = useState(true);
  const [loadError, setLoadError] = useState("");
  const [inviteEmail, setInviteEmail] = useState("");
  const [inviteRole, setInviteRole] = useState<AccessChoice>(workspace.default_role);
  const [inviteError, setInviteError] = useState("");
  const [rowError, setRowError] = useState("");
  const [busy, setBusy] = useState(false);

  const load = useCallback(async () => {
    setLoading(true);
    setLoadError("");
    try {
      const next = await api.getMemberWorkspaceAccess(workspace.id);
      setAccess(next);
    } catch (err) {
      const msg = api.errorMessage(err);
      if (api.isSessionExpired(err)) {
        await onExpired(msg);
        return;
      }
      setLoadError(msg);
    } finally {
      setLoading(false);
    }
  }, [workspace.id, onExpired]);

  useEffect(() => {
    void load();
  }, [load]);

  async function handleInvite(event: FormEvent) {
    event.preventDefault();
    if (busy) return;
    const email = inviteEmail.trim();
    if (!email) {
      setInviteError("Enter the email address of an existing user.");
      return;
    }
    setBusy(true);
    setInviteError("");
    setRowError("");
    try {
      const member = await api.inviteWorkspaceMember(csrf, workspace.id, {
        email,
        role: inviteRole,
      });
      setAccess(prev =>
        prev
          ? {
              ...prev,
              members: sortMembers([
                ...prev.members.filter(row => row.member_id !== member.member_id),
                member,
              ]),
            }
          : prev,
      );
      setInviteEmail("");
      setInviteRole(access?.default_role ?? workspace.default_role);
      await onSaved(`Invited ${member.name}.`);
    } catch (err) {
      const msg = api.errorMessage(err);
      if (api.isSessionExpired(err)) {
        await onExpired(msg);
        return;
      }
      setInviteError(msg);
    } finally {
      setBusy(false);
    }
  }

  async function handleRoleChange(member: WorkspaceAccessMember, choice: RoleChoice) {
    if (busy) return;
    setBusy(true);
    setRowError("");
    try {
      if (choice === "none") {
        await api.removeWorkspaceMember(csrf, workspace.id, member.member_id);
        setAccess(prev =>
          prev
            ? {
                ...prev,
                members: prev.members.filter(row => row.member_id !== member.member_id),
              }
            : prev,
        );
        await onSaved(`Removed ${member.name}.`);
      } else {
        const updated = await api.updateWorkspaceMemberRole(
          csrf,
          workspace.id,
          member.member_id,
          choice,
        );
        setAccess(prev =>
          prev
            ? {
                ...prev,
                members: prev.members.map(row =>
                  row.member_id === updated.member_id ? updated : row,
                ),
              }
            : prev,
        );
        await onSaved(`Updated ${member.name}'s access.`);
      }
    } catch (err) {
      const msg = api.errorMessage(err);
      if (api.isSessionExpired(err)) {
        await onExpired(msg);
        return;
      }
      setRowError(msg);
    } finally {
      setBusy(false);
    }
  }

  const members = access ? sortMembers(access.members) : [];

  return (
    <Modal
      title={`Access · ${workspace.name}`}
      subtitle="Invite existing users by email and choose what each person can do in this collection."
      wide
      busy={busy}
      onClose={onClose}
    >
      <div className="stack">
        <form className="stack" onSubmit={handleInvite}>
          <div className="field">
            <span className="field-label">Invite by email</span>
            <div className="inline-form">
              <label className="field" style={{ flex: 1 }}>
                <input
                  type="email"
                  aria-label="Invite email"
                  required
                  disabled={busy}
                  value={inviteEmail}
                  onChange={event => setInviteEmail(event.target.value)}
                  placeholder="name@example.com"
                />
              </label>
              <div className="segmented" role="group" aria-label="Initial access">
                {(
                  [
                    { value: "viewer", label: "Viewer" },
                    { value: "editor", label: "Editor" },
                  ] as const
                ).map(opt => (
                  <button
                    key={opt.value}
                    type="button"
                    className={inviteRole === opt.value ? "seg-btn seg-active" : "seg-btn"}
                    aria-pressed={inviteRole === opt.value}
                    disabled={busy}
                    onClick={() => setInviteRole(opt.value)}
                  >
                    {opt.label}
                  </button>
                ))}
              </div>
              <button type="submit" className="btn btn-primary" disabled={busy}>
                {busy ? "Inviting…" : "Invite"}
              </button>
            </div>
          </div>
          {inviteError && (
            <p className="alert" role="alert">
              {inviteError}
            </p>
          )}
        </form>

        {loading ? (
          <p className="muted-text" role="status">
            Loading access…
          </p>
        ) : loadError ? (
          <div className="stack">
            <p className="alert" role="alert">
              {loadError}
            </p>
            <button type="button" className="btn" onClick={() => void load()}>
              Retry
            </button>
          </div>
        ) : !members.length ? (
          <p className="empty-inline">No one has access to this collection yet.</p>
        ) : (
          <div className="access-matrix" role="list">
            {members.map(member => {
              const lockedLabel = member.is_owner
                ? "Owner · Editor"
                : member.is_server_admin
                  ? "Server admin · Editor"
                  : undefined;
              const current: AccessChoice = member.effective_role;
              return (
                <div key={member.member_id} role="listitem" className="access-row">
                  <div className="access-name">
                    <span>
                      {member.name}
                      {member.email ? <span className="muted-text"> · {member.email}</span> : null}
                    </span>
                  </div>
                  {lockedLabel ? (
                    <span className="pill">{lockedLabel}</span>
                  ) : (
                    <div className="segmented" role="group" aria-label={`Role for ${member.name}`}>
                      {(
                        [
                          { value: "none", label: "No access" },
                          { value: "viewer", label: "Viewer" },
                          { value: "editor", label: "Editor" },
                        ] as const
                      ).map(opt => (
                        <button
                          key={opt.value}
                          type="button"
                          className={
                            opt.value !== "none" && current === opt.value
                              ? "seg-btn seg-active"
                              : "seg-btn"
                          }
                          aria-pressed={opt.value !== "none" && current === opt.value}
                          disabled={busy}
                          onClick={() => void handleRoleChange(member, opt.value)}
                        >
                          {opt.label}
                        </button>
                      ))}
                    </div>
                  )}
                </div>
              );
            })}
          </div>
        )}

        {rowError && (
          <p className="alert" role="alert">
            {rowError}
          </p>
        )}

        <p className="hint">
          Viewers can sync and inspect history. Editors can also push changes. The collection owner
          and server administrator always have editor access.
        </p>

        <div className="modal-footer">
          <button type="button" className="btn" disabled={busy} onClick={onClose}>
            Close
          </button>
        </div>
      </div>
    </Modal>
  );
}
