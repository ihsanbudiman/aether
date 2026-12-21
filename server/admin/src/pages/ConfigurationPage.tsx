import { useState, type FormEvent } from "react";
import { Monitor, Moon, Shield, ShieldCheck, ShieldOff, Sun } from "lucide-react";
import * as api from "../api";
import { CopyButton } from "../components/CopyButton";
import { Modal } from "../components/Modal";
import { QrCode } from "../components/QrCode";
import type { AdminState, ThemeChoice } from "../types";

interface Props {
  state: AdminState;
  csrf: string;
  theme: ThemeChoice;
  onThemeChange: (next: ThemeChoice) => void;
  onRefresh: (toast?: string) => Promise<void>;
  onAccountRotated: (toast: string) => Promise<void>;
  onExpired: (message: string) => Promise<void>;
}

export function ConfigurationPage({
  state,
  csrf,
  theme,
  onThemeChange,
  onRefresh,
  onAccountRotated,
  onExpired,
}: Props) {
  const { server } = state;
  const serverUrl = server.public_url || location.origin;

  // Server identity form
  const [serverName, setServerName] = useState(server.name);
  const [savingServer, setSavingServer] = useState(false);
  const [serverError, setServerError] = useState("");

  // Admin account credentials form
  const [email, setEmail] = useState(server.email ?? "");
  const [displayName, setDisplayName] = useState(server.display_name ?? server.username);
  const [currentPassword, setCurrentPassword] = useState("");
  const [newPassword, setNewPassword] = useState("");
  const [confirmPassword, setConfirmPassword] = useState("");
  const [savingAccount, setSavingAccount] = useState(false);
  const [accountError, setAccountError] = useState("");

  // Optional 2FA modal flow
  const [mfaModal, setMfaModal] = useState<
    | { step: "start" }
    | { step: "verify"; secret: string }
    | { step: "codes"; codes: string[] }
    | { step: "disable" }
  >();
  const [mfaPassword, setMfaPassword] = useState("");
  const [mfaOtp, setMfaOtp] = useState("");
  const [mfaBusy, setMfaBusy] = useState(false);
  const [mfaError, setMfaError] = useState("");

  async function handleSaveServer(event: FormEvent) {
    event.preventDefault();
    const trimmed = serverName.trim();
    if (!trimmed || trimmed === server.name || savingServer) return;
    setSavingServer(true);
    setServerError("");
    try {
      await api.updateSettings(csrf, trimmed);
      await onRefresh("Server name updated.");
    } catch (err) {
      const msg = api.errorMessage(err);
      if (api.isSessionExpired(err)) {
        await onExpired(msg);
        return;
      }
      setServerError(msg);
    } finally {
      setSavingServer(false);
    }
  }

  async function handleSaveAccount(event: FormEvent) {
    event.preventDefault();
    if (savingAccount) return;
    const trimmedEmail = email.trim();
    const trimmedName = displayName.trim();
    const emailChanged = trimmedEmail !== (server.email ?? "");
    const nameChanged = trimmedName !== (server.display_name ?? server.username);
    const passwordChanged = newPassword.length > 0;
    if (!emailChanged && !nameChanged && !passwordChanged) {
      setAccountError("Change the email, display name, or enter a new password.");
      return;
    }
    if (emailChanged && !trimmedEmail) {
      setAccountError("Enter a valid email address.");
      return;
    }
    if (nameChanged && !trimmedName) {
      setAccountError("Enter a display name.");
      return;
    }
    if (passwordChanged) {
      const bytes = new TextEncoder().encode(newPassword).length;
      if (bytes < 8 || bytes > 256) {
        setAccountError("New password must be between 8 and 256 characters.");
        return;
      }
      if (newPassword !== confirmPassword) {
        setAccountError("New passwords do not match.");
        return;
      }
    }
    setSavingAccount(true);
    setAccountError("");
    try {
      await api.updateAccount(csrf, {
        current_password: currentPassword,
        email: emailChanged ? trimmedEmail : undefined,
        name: nameChanged ? trimmedName : undefined,
        new_password: passwordChanged ? newPassword : undefined,
      });
      setCurrentPassword("");
      setNewPassword("");
      setConfirmPassword("");
      await onAccountRotated("Admin account updated.");
    } catch (err) {
      const msg = api.errorMessage(err);
      if (api.isSessionExpired(err)) {
        await onExpired(msg);
        return;
      }
      setAccountError(msg);
    } finally {
      setSavingAccount(false);
    }
  }

  async function handleStart2fa(event: FormEvent) {
    event.preventDefault();
    if (mfaBusy) return;
    setMfaBusy(true);
    setMfaError("");
    try {
      const secret = await api.startTwoFactor(csrf, mfaPassword);
      setMfaPassword("");
      setMfaOtp("");
      setMfaModal({ step: "verify", secret });
    } catch (err) {
      const msg = api.errorMessage(err);
      if (api.isSessionExpired(err)) {
        await onExpired(msg);
        return;
      }
      setMfaError(msg);
    } finally {
      setMfaBusy(false);
    }
  }

  async function handleEnable2fa(event: FormEvent) {
    event.preventDefault();
    if (mfaBusy) return;
    setMfaBusy(true);
    setMfaError("");
    try {
      const codes = await api.enableTwoFactor(csrf, mfaOtp);
      setMfaOtp("");
      setMfaModal({ step: "codes", codes });
    } catch (err) {
      const msg = api.errorMessage(err);
      if (api.isSessionExpired(err)) {
        await onExpired(msg);
        return;
      }
      setMfaError(msg);
    } finally {
      setMfaBusy(false);
    }
  }

  async function handleDisable2fa(event: FormEvent) {
    event.preventDefault();
    if (mfaBusy) return;
    setMfaBusy(true);
    setMfaError("");
    try {
      await api.disableTwoFactor(csrf, mfaPassword);
      setMfaPassword("");
      setMfaModal(undefined);
      await onRefresh("Two-factor authentication disabled.");
    } catch (err) {
      const msg = api.errorMessage(err);
      if (api.isSessionExpired(err)) {
        await onExpired(msg);
        return;
      }
      setMfaError(msg);
    } finally {
      setMfaBusy(false);
    }
  }

  return (
    <div className="page page-narrow">
      <div className="page-header">
        <div>
          <h1>Configuration</h1>
          <p className="page-subtitle">
            Server identity, desktop connection details, admin credentials, and optional security.
          </p>
        </div>
      </div>

      <section className="config-section">
        <div className="config-section-head">
          <h2>Server &amp; connection</h2>
          <p>Details shown to teammates when they connect Aether Desktop to this server.</p>
        </div>

        <div className="config-card stack">
          <form className="inline-form" onSubmit={handleSaveServer}>
            <label className="field grow">
              <span className="field-label">Server name</span>
              <input
                type="text"
                required
                maxLength={128}
                disabled={savingServer}
                value={serverName}
                onChange={event => setServerName(event.target.value)}
                placeholder="Aether"
              />
            </label>
            <button
              type="submit"
              className="btn btn-primary"
              disabled={savingServer || !serverName.trim() || serverName.trim() === server.name}
            >
              {savingServer ? "Saving…" : "Save name"}
            </button>
          </form>
          {serverError && (
            <p className="alert" role="alert">
              {serverError}
            </p>
          )}

          <div className="divider" />

          <div className="copy-field">
            <span className="field-label">Server URL</span>
            <div className="copy-row">
              <code>{serverUrl}</code>
              <CopyButton value={serverUrl} />
            </div>
            <p className="hint">
              Teammates connect in Aether Desktop with this Server URL and their email and password
              (or an API key issued on the API keys page).
            </p>
          </div>

          <div className="meta-grid">
            <div className="meta-item">
              <span className="field-label">Instance ID</span>
              <div className="inline-mono">
                <code>{server.instance_id}</code>
                <CopyButton value={server.instance_id} label="Copy" variant="ghost" />
              </div>
            </div>
            <div className="meta-item">
              <span className="field-label">Sync API</span>
              <span className="pill">v{server.api_version}</span>
            </div>
          </div>
        </div>
      </section>

      <section className="config-section">
        <div className="config-section-head">
          <h2>Admin account</h2>
          <p>Update your administrator email, display name, or password. Changing the password signs out other browsers and desktop sessions.</p>
        </div>

        <form className="config-card stack" onSubmit={handleSaveAccount}>
          <div className="field-grid">
            <label className="field">
              <span className="field-label">Email</span>
              <input
                type="email"
                required
                maxLength={254}
                autoComplete="email"
                disabled={savingAccount}
                value={email}
                onChange={event => setEmail(event.target.value)}
                placeholder="admin@example.com"
              />
            </label>
            <label className="field">
              <span className="field-label">Display name</span>
              <input
                type="text"
                required
                maxLength={128}
                autoComplete="name"
                disabled={savingAccount}
                value={displayName}
                onChange={event => setDisplayName(event.target.value)}
              />
            </label>
          </div>

          <div className="field-grid">
            <label className="field">
              <span className="field-label">Current password</span>
              <input
                type="password"
                required
                autoComplete="current-password"
                disabled={savingAccount}
                value={currentPassword}
                onChange={event => setCurrentPassword(event.target.value)}
                placeholder="Required to save changes"
              />
            </label>
            <div />
          </div>

          <div className="field-grid">
            <label className="field">
              <span className="field-label">New password (optional)</span>
              <input
                type="password"
                autoComplete="new-password"
                disabled={savingAccount}
                value={newPassword}
                onChange={event => setNewPassword(event.target.value)}
                placeholder="At least 8 characters"
              />
            </label>
            <label className="field">
              <span className="field-label">Confirm new password</span>
              <input
                type="password"
                autoComplete="new-password"
                disabled={savingAccount || !newPassword}
                value={confirmPassword}
                onChange={event => setConfirmPassword(event.target.value)}
                placeholder="Repeat new password"
              />
            </label>
          </div>

          {accountError && (
            <p className="alert" role="alert">
              {accountError}
            </p>
          )}

          <div className="card-footer">
            <button
              type="submit"
              className="btn btn-primary"
              disabled={
                savingAccount ||
                !currentPassword ||
                (email.trim() === (server.email ?? "") &&
                  displayName.trim() === (server.display_name ?? server.username) &&
                  !newPassword)
              }
            >
              {savingAccount ? "Saving…" : "Update account"}
            </button>
          </div>
        </form>
      </section>

      <section className="config-section">
        <div className="config-section-head">
          <h2>Two-factor authentication</h2>
          <p>Optional extra verification at sign-in using any standard TOTP authenticator app.</p>
        </div>

        <div className="config-card config-row">
          <div className="mfa-status">
            {server.two_factor_enabled ? (
              <ShieldCheck size={20} className="icon-ok" aria-hidden />
            ) : (
              <Shield size={20} className="icon-muted" aria-hidden />
            )}
            <div>
              <strong>
                {server.two_factor_enabled ? "Authenticator app enabled" : "Off (password only)"}
              </strong>
              <p className="hint">
                {server.two_factor_enabled
                  ? `${server.recovery_codes_remaining} unused recovery ${
                      server.recovery_codes_remaining === 1 ? "code" : "codes"
                    } remaining.`
                  : "Enable 2FA if this admin console is exposed on the public internet."}
              </p>
            </div>
          </div>

          {server.two_factor_enabled ? (
            <button
              type="button"
              className="btn btn-danger-ghost"
              onClick={() => {
                setMfaPassword("");
                setMfaError("");
                setMfaModal({ step: "disable" });
              }}
            >
              <ShieldOff size={15} aria-hidden />
              Disable 2FA
            </button>
          ) : (
            <button
              type="button"
              className="btn"
              onClick={() => {
                setMfaPassword("");
                setMfaError("");
                setMfaModal({ step: "start" });
              }}
            >
              <ShieldCheck size={15} aria-hidden />
              Enable 2FA
            </button>
          )}
        </div>
      </section>

      <section className="config-section">
        <div className="config-section-head">
          <h2>Appearance</h2>
          <p>Choose how this admin console looks in your browser.</p>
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

      {mfaModal?.step === "start" && (
        <Modal title="Enable two-factor authentication" busy={mfaBusy} onClose={() => setMfaModal(undefined)}>
          <form className="stack" onSubmit={handleStart2fa}>
            <p className="hint">Confirm your admin password to generate an authenticator setup code.</p>
            <label className="field">
              <span className="field-label">Current password</span>
              <input
                type="password"
                required
                autoFocus
                autoComplete="current-password"
                disabled={mfaBusy}
                value={mfaPassword}
                onChange={event => setMfaPassword(event.target.value)}
              />
            </label>
            {mfaError && (
              <p className="alert" role="alert">
                {mfaError}
              </p>
            )}
            <div className="modal-footer">
              <button
                type="button"
                className="btn"
                disabled={mfaBusy}
                onClick={() => setMfaModal(undefined)}
              >
                Cancel
              </button>
              <button type="submit" className="btn btn-primary" disabled={mfaBusy || !mfaPassword}>
                {mfaBusy ? "Checking…" : "Continue"}
              </button>
            </div>
          </form>
        </Modal>
      )}

      {mfaModal?.step === "verify" && (
        <Modal
          title="Scan authenticator QR code"
          subtitle="Add this server to 1Password, Apple Passwords, Bitwarden, or Google Authenticator."
          busy={mfaBusy}
          onClose={() => setMfaModal(undefined)}
        >
          <form className="stack" onSubmit={handleEnable2fa}>
            <div className="qr-box">
              <QrCode secret={mfaModal.secret} accountLabel={`${server.email || server.username}@${location.host}`} />
            </div>
            <div className="copy-field">
              <span className="field-label">Manual setup key</span>
              <div className="copy-row">
                <code className="secret-value">{mfaModal.secret}</code>
                <CopyButton value={mfaModal.secret} />
              </div>
            </div>
            <label className="field">
              <span className="field-label">6-digit verification code</span>
              <input
                type="text"
                required
                autoFocus
                inputMode="numeric"
                autoComplete="one-time-code"
                pattern="[0-9\s]{6,8}"
                maxLength={8}
                disabled={mfaBusy}
                value={mfaOtp}
                onChange={event => setMfaOtp(event.target.value)}
                placeholder="000000"
              />
            </label>
            {mfaError && (
              <p className="alert" role="alert">
                {mfaError}
              </p>
            )}
            <div className="modal-footer">
              <button
                type="button"
                className="btn"
                disabled={mfaBusy}
                onClick={() => setMfaModal(undefined)}
              >
                Cancel
              </button>
              <button type="submit" className="btn btn-primary" disabled={mfaBusy || mfaOtp.trim().length < 6}>
                {mfaBusy ? "Verifying…" : "Enable 2FA"}
              </button>
            </div>
          </form>
        </Modal>
      )}

      {mfaModal?.step === "codes" && (
        <Modal
          title="Save your recovery codes"
          subtitle="Keep these somewhere safe. Each code can be used once if you lose access to your authenticator."
          onClose={() => {
            setMfaModal(undefined);
            void onRefresh("Two-factor authentication enabled.");
          }}
        >
          <div className="stack">
            <ul className="recovery-grid">
              {mfaModal.codes.map(code => (
                <li key={code}>
                  <code>{code}</code>
                </li>
              ))}
            </ul>
            <div className="modal-footer">
              <CopyButton value={mfaModal.codes.join("\n")} label="Copy all codes" />
              <button
                type="button"
                className="btn btn-primary"
                onClick={() => {
                  setMfaModal(undefined);
                  void onRefresh("Two-factor authentication enabled.");
                }}
              >
                Done
              </button>
            </div>
          </div>
        </Modal>
      )}

      {mfaModal?.step === "disable" && (
        <Modal title="Disable two-factor authentication" busy={mfaBusy} onClose={() => setMfaModal(undefined)}>
          <form className="stack" onSubmit={handleDisable2fa}>
            <p className="hint">
              Enter your current password to return to password-only sign-in.
            </p>
            <label className="field">
              <span className="field-label">Current password</span>
              <input
                type="password"
                required
                autoFocus
                autoComplete="current-password"
                disabled={mfaBusy}
                value={mfaPassword}
                onChange={event => setMfaPassword(event.target.value)}
              />
            </label>
            {mfaError && (
              <p className="alert" role="alert">
                {mfaError}
              </p>
            )}
            <div className="modal-footer">
              <button
                type="button"
                className="btn"
                disabled={mfaBusy}
                onClick={() => setMfaModal(undefined)}
              >
                Cancel
              </button>
              <button type="submit" className="btn btn-danger" disabled={mfaBusy || !mfaPassword}>
                {mfaBusy ? "Disabling…" : "Disable 2FA"}
              </button>
            </div>
          </form>
        </Modal>
      )}
    </div>
  );
}
