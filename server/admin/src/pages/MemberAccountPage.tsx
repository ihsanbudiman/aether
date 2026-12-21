import { useState, type FormEvent } from "react";
import { Monitor, Moon, Sun } from "lucide-react";
import * as api from "../api";
import { CopyButton } from "../components/CopyButton";
import type { MemberState, ThemeChoice } from "../types";

interface Props {
  state: MemberState;
  csrf: string;
  theme: ThemeChoice;
  onThemeChange: (next: ThemeChoice) => void;
  onPasswordChanged: () => Promise<void>;
  onExpired: (message: string) => Promise<void>;
}

export function MemberAccountPage({
  state,
  csrf,
  theme,
  onThemeChange,
  onPasswordChanged,
  onExpired,
}: Props) {
  const [currentPassword, setCurrentPassword] = useState("");
  const [newPassword, setNewPassword] = useState("");
  const [confirmPassword, setConfirmPassword] = useState("");
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState("");

  const serverUrl = state.server.public_url || location.origin;

  async function handlePasswordSubmit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (saving) return;
    const bytes = new TextEncoder().encode(newPassword).length;
    if (bytes < 8 || bytes > 256) {
      setError("New password must be between 8 and 256 characters.");
      return;
    }
    if (newPassword !== confirmPassword) {
      setError("New passwords do not match.");
      return;
    }
    setSaving(true);
    setError("");
    try {
      await api.changeOwnPassword(csrf, {
        current_password: currentPassword,
        new_password: newPassword,
      });
      setCurrentPassword("");
      setNewPassword("");
      setConfirmPassword("");
      await onPasswordChanged();
    } catch (err) {
      const msg = api.errorMessage(err);
      if (api.isSessionExpired(err)) {
        await onExpired(msg);
        return;
      }
      setError(msg);
    } finally {
      setSaving(false);
    }
  }

  return (
    <div className="page page-narrow">
      <div className="page-header">
        <div>
          <h1>Account</h1>
          <p className="page-subtitle">Your profile, password, and appearance preferences.</p>
        </div>
      </div>

      <section className="config-section">
        <div className="config-section-head">
          <h2>Account</h2>
          <p>Your account details on this server.</p>
        </div>
        <div className="config-card stack">
          <label className="field">
            <span className="field-label">Display name</span>
            <input type="text" readOnly value={state.member.name} />
          </label>
          <label className="field">
            <span className="field-label">Email</span>
            <input type="email" readOnly value={state.member.email} />
          </label>
          <div className="copy-field">
            <span className="field-label">Server URL</span>
            <div className="copy-row">
              <code>{serverUrl}</code>
              <CopyButton value={serverUrl} />
            </div>
          </div>
        </div>
      </section>

      <section className="config-section">
        <div className="config-section-head">
          <h2>Password</h2>
          <p>Changing your password signs out your other sessions.</p>
        </div>
        <form className="config-card stack" onSubmit={handlePasswordSubmit}>
          <label className="field">
            <span className="field-label">Current password</span>
            <input
              type="password"
              required
              autoComplete="current-password"
              disabled={saving}
              value={currentPassword}
              onChange={event => setCurrentPassword(event.target.value)}
            />
          </label>
          <label className="field">
            <span className="field-label">New password</span>
            <input
              type="password"
              required
              autoComplete="new-password"
              disabled={saving}
              value={newPassword}
              onChange={event => setNewPassword(event.target.value)}
              placeholder="At least 8 characters"
            />
          </label>
          <label className="field">
            <span className="field-label">Confirm new password</span>
            <input
              type="password"
              required
              autoComplete="new-password"
              disabled={saving}
              value={confirmPassword}
              onChange={event => setConfirmPassword(event.target.value)}
            />
          </label>
          {error && (
            <p className="alert" role="alert">
              {error}
            </p>
          )}
          <div className="card-footer">
            <button type="submit" className="btn btn-primary" disabled={saving}>
              {saving ? "Updating…" : "Change password"}
            </button>
          </div>
        </form>
      </section>

      <section className="config-section">
        <div className="config-section-head">
          <h2>Appearance</h2>
          <p>Choose how the console looks in your browser.</p>
        </div>
        <div className="config-card config-row">
          <div>
            <strong>Theme</strong>
            <p className="hint">Follows your system preference by default.</p>
          </div>
          <div className="segmented" role="group" aria-label="Theme">
            {(
              [
                { id: "system", label: "System", icon: Monitor },
                { id: "dark", label: "Dark", icon: Moon },
                { id: "light", label: "Light", icon: Sun },
              ] as const
            ).map(opt => {
              const Icon = opt.icon;
              return (
                <button
                  key={opt.id}
                  type="button"
                  className={theme === opt.id ? "seg-btn seg-active" : "seg-btn"}
                  aria-pressed={theme === opt.id}
                  onClick={() => onThemeChange(opt.id)}
                >
                  <Icon size={14} aria-hidden />
                  {opt.label}
                </button>
              );
            })}
          </div>
        </div>
      </section>
    </div>
  );
}
