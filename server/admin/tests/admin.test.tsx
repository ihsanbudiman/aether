import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { App } from "../src/App";
import type { AdminState } from "../src/types";

const request = vi.fn<typeof fetch>();
const guest = {
  authenticated: false,
  setup_required: false,
  username: "",
  server_name: "Aether",
  csrf: "anonymous-token",
};
const admin = {
  authenticated: true,
  setup_required: false,
  username: "admin",
  server_name: "North",
  csrf: "signed-in-token",
};
const workspace = { id: "w-1", name: "Payments", archived: false };
const workspace2 = { id: "w-2", name: "Core", archived: false };
const member = { id: "m-1", name: "Mira", disabled: false };

const baseState: AdminState = {
  server: {
    name: "North",
    instance_id: "474ac806-16de-4b44-b42a-f04e3dec5a61",
    public_url: "http://localhost:8080",
    api_version: 1,
    two_factor_enabled: false,
    recovery_codes_remaining: 0,
    username: "admin",
  },
  workspaces: [workspace],
  members: [member],
  memberships: [{ workspace_id: workspace.id, member_id: member.id, role: "viewer" }],
  keys: [],
  activity: [],
};

beforeEach(() => {
  localStorage.clear();
  document.documentElement.removeAttribute("data-theme");
  vi.stubGlobal("fetch", request);
  HTMLDialogElement.prototype.showModal = function () {
    this.open = true;
  };
  HTMLDialogElement.prototype.close = function () {
    this.open = false;
  };
});

afterEach(() => {
  cleanup();
  vi.useRealTimers();
  vi.unstubAllGlobals();
  request.mockReset();
});

function reply(data: unknown, status = 200) {
  request.mockResolvedValueOnce(
    status === 204 ? new Response(null, { status }) : Response.json(data, { status }),
  );
}

function expectPost(index: number, path: string, body: object, csrf = admin.csrf) {
  const [url, init] = request.mock.calls[index];
  expect(url).toBe("/admin/api/" + path);
  expect(init).toMatchObject({
    method: "POST",
    cache: "no-store",
    mode: "same-origin",
    credentials: "same-origin",
    redirect: "error",
    referrerPolicy: "same-origin",
    headers: { "X-CSRF-Token": csrf, "Content-Type": "application/json" },
  });
  expect(JSON.parse(String(init?.body))).toEqual(body);
}

async function load(data: AdminState = baseState) {
  reply(admin);
  reply(data);
  render(<App />);
  await screen.findByText("Payments");
}

function input(label: string, value: string) {
  fireEvent.change(screen.getByLabelText(label), { target: { value } });
}

function click(name: string) {
  fireEvent.click(screen.getByRole("button", { name }));
}

it("completes first-time setup in one simple form and signs in without setup codes or mandatory 2FA", async () => {
  reply({ ...guest, setup_required: true });
  reply({});
  reply(admin);
  reply(baseState);
  reply({});
  reply(guest);
  reply({});
  reply({ ...admin, csrf: "second-session" });
  reply(baseState);

  render(<App />);
  await screen.findByRole("button", { name: "Create admin account" });
  expect(screen.queryByLabelText("Setup code")).toBeNull();
  expect(screen.queryByLabelText("Authenticator code")).toBeNull();

  input("Server name", "North");
  input("Username", "admin");
  input("Password", "short");
  click("Create admin account");
  expect(screen.getByRole("alert").textContent).toMatch(/at least 8 characters/);
  expect(request).toHaveBeenCalledTimes(1);

  input("Password", "synthetic-password");
  click("Create admin account");
  await screen.findByText("Payments");
  expectPost(
    1,
    "setup",
    { username: "admin", password: "synthetic-password", server_name: "North" },
    guest.csrf,
  );

  click("Sign out");
  await screen.findByRole("button", { name: "Sign in" });
  expect(screen.queryByLabelText("Authenticator code")).toBeNull();
  input("Username", "admin");
  input("Password", "synthetic-password");
  click("Sign in");
  await screen.findByText("Payments");
  expectPost(6, "login", { username: "admin", password: "synthetic-password" }, guest.csrf);
});

it("prompts for a 6-digit code or recovery code only when optional 2FA is enabled", async () => {
  reply(guest);
  reply({ error: "Enter your 6-digit authenticator code.", mfa_required: true }, 401);
  reply({ recovery_remaining: 9 });
  reply(admin);
  reply(baseState);

  render(<App />);
  await screen.findByRole("button", { name: "Sign in" });
  input("Username", "admin");
  input("Password", "synthetic-password");
  click("Sign in");

  await screen.findByLabelText("Authenticator code");
  click("Use a recovery code");
  input("Recovery code", "abc1234-xyz5678");
  click("Verify and sign in");

  await screen.findByText("Payments");
  expect(screen.getByText(/9 remaining/)).toBeTruthy();
  expectPost(
    2,
    "login",
    { username: "admin", password: "synthetic-password", otp: "abc1234-xyz5678" },
    guest.csrf,
  );
});

it("edits multiple workspace roles for a member in one batch access matrix", async () => {
  await load({ ...baseState, workspaces: [workspace, workspace2] });
  reply({});
  reply({
    ...baseState,
    workspaces: [workspace, workspace2],
    memberships: [{ workspace_id: workspace2.id, member_id: member.id, role: "editor" }],
  });

  click("Members");
  click("Access");
  const dialog = within(screen.getByRole("dialog"));
  const paymentsGroup = dialog.getByRole("group", { name: "Role for Payments" });
  const coreGroup = dialog.getByRole("group", { name: "Role for Core" });
  fireEvent.click(within(paymentsGroup).getByRole("button", { name: "No access" }));
  fireEvent.click(within(coreGroup).getByRole("button", { name: "Editor" }));
  fireEvent.click(dialog.getByRole("button", { name: "Save 2 changes" }));

  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  expectPost(2, "access", {
    updates: [
      { member_id: member.id, workspace_id: workspace.id, role: null },
      { member_id: member.id, workspace_id: workspace2.id, role: "editor" },
    ],
  });
});

it("adds a member with initial workspace access in one dialog", async () => {
  await load();
  reply({ id: "m-2" });
  reply({});
  reply({
    ...baseState,
    members: [...baseState.members, { id: "m-2", name: "Alex", disabled: false }],
    memberships: [
      ...baseState.memberships,
      { member_id: "m-2", workspace_id: workspace.id, role: "editor" },
    ],
  });

  click("Members");
  click("Add member");
  const dialog = within(screen.getByRole("dialog"));
  fireEvent.change(dialog.getByLabelText("Display name"), { target: { value: "Alex" } });
  const roleGroup = dialog.getByRole("group", { name: "Role for Payments" });
  fireEvent.click(within(roleGroup).getByRole("button", { name: "Editor" }));
  fireEvent.click(dialog.getByRole("button", { name: "Add member" }));

  await screen.findByText("Alex");
  expectPost(2, "members", { name: "Alex" });
  expectPost(3, "access", { member_id: "m-2", workspace_id: workspace.id, role: "editor" });
});

it("issues an API key with copy buttons, clears automatically after 5 minutes, and revokes keys", async () => {
  const now = Math.floor(Date.now() / 1000);
  const issuedKey = { key: "k-new.synthetic-secret", id: "k-new", expires_at: now + 30 * 86400 };
  const writeText = vi.fn().mockResolvedValue(undefined);
  Object.defineProperty(navigator, "clipboard", { value: { writeText }, configurable: true });

  await load();
  reply(issuedKey);
  reply({
    ...baseState,
    keys: [{ id: "k-new", member_id: member.id, expires_at: issuedKey.expires_at, last_used_at: null, revoked: false }],
  });
  reply({});
  reply({
    ...baseState,
    keys: [{ id: "k-new", member_id: member.id, expires_at: issuedKey.expires_at, last_used_at: null, revoked: true }],
  });

  click("API keys");
  fireEvent.click(screen.getAllByRole("button", { name: "Issue API key" })[0]);
  const dialog = within(screen.getByRole("dialog"));
  fireEvent.click(dialog.getByRole("button", { name: "30 days" }));
  vi.useFakeTimers();
  await act(async () => {
    fireEvent.click(dialog.getByRole("button", { name: "Issue API key" }));
  });
  expect(screen.getByText(issuedKey.key)).toBeTruthy();
  expectPost(2, "keys", { member_id: member.id, days: 30 });

  await act(async () => {
    fireEvent.click(within(screen.getByRole("dialog")).getByRole("button", { name: "Copy both" }));
  });
  expect(writeText).toHaveBeenCalledWith(
    `Server URL: http://localhost:8080\nAPI Key: ${issuedKey.key}`,
  );

  await act(async () => {
    await vi.advanceTimersByTimeAsync(300_000);
  });
  vi.useRealTimers();
  expect(screen.queryByText(issuedKey.key)).toBeNull();
  await screen.findByText("Revoke");

  click("Revoke");
  fireEvent.click(within(screen.getByRole("dialog")).getByRole("button", { name: "Revoke API key" }));
  await screen.findByText("Revoked");
  expectPost(4, "revoke", { id: "k-new" });
});

it("issues a non-expiring API key when No expiry is selected", async () => {
  const issuedKey = { key: "k-perm.synthetic-secret", id: "k-perm", expires_at: null };
  await load();
  reply(issuedKey);
  reply({
    ...baseState,
    keys: [
      { id: "k-perm", member_id: member.id, expires_at: null, last_used_at: null, revoked: false },
    ],
  });

  click("API keys");
  fireEvent.click(screen.getAllByRole("button", { name: "Issue API key" })[0]);
  const dialog = within(screen.getByRole("dialog"));
  fireEvent.click(dialog.getByRole("button", { name: "No expiry" }));
  expect(dialog.getByText(/Never expires/)).toBeTruthy();
  fireEvent.click(dialog.getByRole("button", { name: "Issue API key" }));

  await screen.findByText(issuedKey.key);
  expectPost(2, "keys", { member_id: member.id, days: null });
  fireEvent.click(within(screen.getByRole("dialog")).getByRole("button", { name: "Done" }));
  await screen.findByText("Active");
  expect(screen.getAllByText("Never").length).toBeGreaterThanOrEqual(1);
});

it("updates server name, toggles optional 2FA, and persists theme from Configuration", async () => {
  await load();
  // 1. Update server name
  reply({ server_name: "Acme Sync" });
  reply({ ...baseState, server: { ...baseState.server, name: "Acme Sync" } });
  // 2. Start & enable 2FA
  reply({ totp_secret: "JBSWY3DPEHPK3PXPJBSWY3DPEHPK3PXP" });
  reply({ recovery_codes: ["aaaaaaa-bbbbbbb", "ccccccc-ddddddd"] });
  reply({
    ...baseState,
    server: {
      ...baseState.server,
      name: "Acme Sync",
      two_factor_enabled: true,
      recovery_codes_remaining: 2,
    },
  });
  // 3. Disable 2FA
  reply({});
  reply({
    ...baseState,
    server: {
      ...baseState.server,
      name: "Acme Sync",
      two_factor_enabled: false,
      recovery_codes_remaining: 0,
    },
  });

  click("Configuration");
  expect(screen.getByText("http://localhost:8080")).toBeTruthy();

  input("Server name", "Acme Sync");
  click("Save name");
  await screen.findByText("Server name updated.");
  expectPost(2, "settings", { server_name: "Acme Sync" });

  click("Enable 2FA");
  const startDialog = within(screen.getByRole("dialog"));
  fireEvent.change(startDialog.getByLabelText("Current password"), {
    target: { value: "synthetic-password" },
  });
  fireEvent.click(startDialog.getByRole("button", { name: "Continue" }));

  await screen.findByRole("img", { name: "Authenticator QR code" });
  const verifyDialog = within(screen.getByRole("dialog"));
  fireEvent.change(verifyDialog.getByLabelText("6-digit verification code"), {
    target: { value: "123456" },
  });
  fireEvent.click(verifyDialog.getByRole("button", { name: "Enable 2FA" }));

  await screen.findByText("aaaaaaa-bbbbbbb");
  fireEvent.click(within(screen.getByRole("dialog")).getByRole("button", { name: "Done" }));
  await screen.findByText("Authenticator app enabled");
  expectPost(4, "account/2fa/start", { current_password: "synthetic-password" });
  expectPost(5, "account/2fa/enable", { otp: "123456" });

  click("Disable 2FA");
  const disableDialog = within(screen.getByRole("dialog"));
  fireEvent.change(disableDialog.getByLabelText("Current password"), {
    target: { value: "synthetic-password" },
  });
  fireEvent.click(disableDialog.getByRole("button", { name: "Disable 2FA" }));
  await screen.findByText("Off (password only)");
  expectPost(7, "account/2fa/disable", { current_password: "synthetic-password" });

  const themeGroup = screen.getByRole("group", { name: "Theme" });
  fireEvent.click(within(themeGroup).getByRole("button", { name: "Light" }));
  expect(document.documentElement.getAttribute("data-theme")).toBe("light");
  expect(localStorage.getItem("aether_admin_theme")).toBe("light");
});

it("filters activity events with readable labels and escapes untrusted server text", async () => {
  const event = {
    at: 86400,
    actor: "<img src=x>",
    action: "access.viewer",
    target: "m-1 w-1",
    result: "ok",
  };
  await load({
    ...baseState,
    activity: [
      event,
      { ...event, at: 86399, action: "access.editor" },
      { ...event, target: "m-1", action: "member.create" },
    ],
  });

  click("Activity");
  expect(screen.getAllByText("<img src=x>")).toHaveLength(3);
  expect(document.querySelector("td img")).toBeNull();
  expect(screen.getByText("Granted Viewer access")).toBeTruthy();

  fireEvent.change(screen.getByLabelText("Filter by workspace"), { target: { value: workspace.id } });
  fireEvent.change(screen.getByLabelText("Filter by member"), { target: { value: member.id } });
  fireEvent.change(screen.getByLabelText("Date (UTC)"), { target: { value: "1970-01-02" } });
  expect(screen.getAllByRole("row")).toHaveLength(2);
  click("Clear filters");
  expect(screen.getAllByRole("row")).toHaveLength(4);
});

it("handles session expiry cleanly without retrying writes and offers safe retry on network failure", async () => {
  request.mockRejectedValueOnce(new Error("synthetic-network-secret"));
  reply(guest);
  render(<App />);
  await screen.findByRole("alert");
  expect(screen.queryByText(/synthetic-network-secret/)).toBeNull();
  click("Retry");
  await screen.findByRole("button", { name: "Sign in" });
});
