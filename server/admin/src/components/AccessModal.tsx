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

const ROLE_OPTIONS: { value: RoleChoice; label: string }[] = [
  { value: "", label: "No access" },
  { value: "viewer", label: "Viewer" },
  { value: "editor", label: "Editor" },
];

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
  const rows = useMemo(() => {
    if (workspace) {
      return state.members
        .filter(m => !m.disabled)
        .map(m => {
          const current =
            state.memberships.find(
              row => row.workspace_id === workspace.id && row.member_id === m.id,
            )?.role ?? "";
          return { id: m.id, name: m.name, initial: current as RoleChoice };
        });
    }
    if (member) {
      return state.workspaces
        .filter(w => !w.archived)
        .map(w => {
          const current =
            state.memberships.find(
              row => row.workspace_id === w.id && row.member_id === member.id,
            )?.role ?? "";
          return { id: w.id, name: w.name, initial: current as RoleChoice };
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
  const locked = Boolean(workspace?.archived || member?.disabled);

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
        {locked && (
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
              return (
                <div
                  key={row.id}
                  role="listitem"
                  className={changed ? "access-row access-row-dirty" : "access-row"}
                >
                  <div className="access-name">
                    <span>{row.name}</span>
                    {changed && <span className="pill pill-accent">Modified</span>}
                  </div>
                  <div className="segmented" role="group" aria-label={`Role for ${row.name}`}>
                    {ROLE_OPTIONS.map(opt => {
                      const disabled = busy || (locked && opt.value !== "");
                      return (
                        <button
                          key={opt.label}
                          type="button"
                          className={current === opt.value ? "seg-btn seg-active" : "seg-btn"}
                          aria-pressed={current === opt.value}
                          disabled={disabled}
                          onClick={() => setDraft(prev => ({ ...prev, [row.id]: opt.value }))}
                        >
                          {opt.label}
                        </button>
                      );
                    })}
                  </div>
                </div>
              );
            })}
          </div>
        )}

        <p className="hint">
          Viewers can sync and inspect history. Editors can also push changes. Changes take effect
          immediately on existing API keys.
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
