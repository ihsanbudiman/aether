import { useMemo, useState, type FormEvent } from "react";
import * as api from "../api";
import type { AccessUpdate, AdminState, Member, Role, Workspace } from "../types";
import { Modal } from "./Modal";

type RoleChoice = "" | Role;

interface Props {
  state: AdminState;
  csrf: string;
  workspace?: Workspace;
  member?: Member;
  onClose: () => void;
  onSaved: (message: string) => Promise<void>;
  onExpired: (message: string) => Promise<void>;
}

interface Row {
  id: string;
  name: string;
  email?: string | null;
  initial: RoleChoice;
  defaultRole: Role;
  lockedLabel?: string;
}

function membershipChoice(
  state: AdminState,
  workspaceId: string,
  memberId: string,
  defaultRole: Role,
): RoleChoice {
  const row = state.memberships.find(
    membership =>
      membership.workspace_id === workspaceId && membership.member_id === memberId,
  );
  if (!row) return "";
  return row.role ?? defaultRole;
}

export function AccessModal({
  state,
  csrf,
  workspace,
  member,
  onClose,
  onSaved,
  onExpired,
}: Props) {
  const isWorkspaceMode = Boolean(workspace);
  const rows = useMemo<Row[]>(() => {
    if (workspace) {
      return state.members
        .filter(
          m => !m.disabled || m.id === workspace.owner_id || m.is_server_admin,
        )
        .map(m => {
          const isOwner = m.id === workspace.owner_id;
          const lockedLabel = isOwner
            ? "Owner · Editor"
            : m.is_server_admin
              ? "Server admin · Editor"
              : undefined;
          return {
            id: m.id,
            name: m.name,
            email: m.email,
            initial: membershipChoice(state, workspace.id, m.id, workspace.default_role),
            defaultRole: workspace.default_role,
            lockedLabel,
          };
        });
    }
    if (member) {
      return state.workspaces
        .filter(w => !w.archived)
        .map(w => {
          const isOwner = w.owner_id === member.id;
          const lockedLabel = member.is_server_admin
            ? "Server admin · Editor"
            : isOwner
              ? "Owner · Editor"
              : undefined;
          return {
            id: w.id,
            name: w.name,
            initial: membershipChoice(state, w.id, member.id, w.default_role),
            defaultRole: w.default_role,
            lockedLabel,
          };
        });
    }
    return [];
  }, [state, workspace, member]);

  const [draft, setDraft] = useState<Record<string, RoleChoice>>(() =>
    Object.fromEntries(rows.map(row => [row.id, row.initial])),
  );
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");

  const updates = useMemo<AccessUpdate[]>(() => {
    const list: AccessUpdate[] = [];
    for (const row of rows) {
      if (row.lockedLabel) continue;
      const next = draft[row.id] ?? "";
      if (next !== row.initial) {
        list.push({
          member_id: workspace ? row.id : member!.id,
          workspace_id: workspace ? workspace.id : row.id,
          role: next === "" ? null : next,
        });
      }
    }
    return list;
  }, [rows, draft, workspace, member]);

  async function handleSubmit(event: FormEvent) {
    event.preventDefault();
    if (busy || !updates.length) return;
    setBusy(true);
    setError("");
    try {
      await api.updateAccess(csrf, updates);
      await onSaved(
        updates.length === 1
          ? "Workspace access updated."
          : `Updated ${updates.length} access assignments.`,
      );
      onClose();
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

  const targetName = workspace?.name ?? member?.name ?? "";
  const formLocked = Boolean(workspace?.archived || member?.disabled);

  return (
    <Modal
      title={`Access · ${targetName}`}
      subtitle={
        isWorkspaceMode
          ? "Choose which active members can read or edit this workspace."
          : "Choose which active workspaces this member can access."
      }
      wide
      busy={busy}
      onClose={onClose}
    >
      <form className="stack" onSubmit={handleSubmit}>
        {formLocked && (
          <p className="callout callout-warn">
            {workspace?.archived
              ? "Restore this workspace before granting new access."
              : "Enable this member before granting new access."}
          </p>
        )}

        {!rows.length ? (
          <p className="empty-inline">
            {isWorkspaceMode
              ? "No active members yet. Add a member first."
              : "No active workspaces yet. Create a workspace first."}
          </p>
        ) : (
          <div className="access-matrix" role="list">
            {rows.map(row => {
              const current = draft[row.id] ?? "";
              const changed = current !== row.initial;
              const options: { value: RoleChoice; label: string }[] = [
                { value: "", label: "No access" },
                { value: "viewer", label: "Viewer" },
                { value: "editor", label: "Editor" },
              ];
              return (
                <div
                  key={row.id}
                  role="listitem"
                  className={changed ? "access-row access-row-dirty" : "access-row"}
                >
                  <div className="access-name">
                    <span>
                      {row.name}
                      {row.email ? <span className="muted-text"> · {row.email}</span> : null}
                    </span>
                    {changed && <span className="pill pill-accent">Modified</span>}
                  </div>
                  {row.lockedLabel ? (
                    <span className="pill">{row.lockedLabel}</span>
                  ) : (
                    <div className="segmented" role="group" aria-label={`Role for ${row.name}`}>
                      {options.map(opt => {
                        const disabled = busy || (formLocked && opt.value !== "");
                        return (
                          <button
                            key={opt.value || "none"}
                            type="button"
                            className={current === opt.value ? "seg-btn seg-active" : "seg-btn"}
                            aria-pressed={current === opt.value}
                            disabled={disabled}
                            onClick={() =>
                              setDraft(prev => ({ ...prev, [row.id]: opt.value }))
                            }
                          >
                            {opt.label}
                          </button>
                        );
                      })}
                    </div>
                  )}
                </div>
              );
            })}
          </div>
        )}

        <p className="hint">
          Viewers can sync and inspect history. Editors can also push changes. Changes take effect
          immediately.
        </p>

        {error && (
          <p className="alert" role="alert">
            {error}
          </p>
        )}

        <div className="modal-footer">
          <button type="button" className="btn" disabled={busy} onClick={onClose}>
            Cancel
          </button>
          <button type="submit" className="btn btn-primary" disabled={busy || !updates.length}>
            {busy
              ? "Saving…"
              : updates.length > 1
                ? `Save ${updates.length} changes`
                : "Save access"}
          </button>
        </div>
      </form>
    </Modal>
  );
}
