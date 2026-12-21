import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { App } from "../src/App";
import type { AdminState, MemberState } from "../src/types";
import { chunkAccessUpdates } from "../src/utils";

const request = vi.fn<typeof fetch>();
const guest = {
  authenticated: false,
  setup_required: false,
  kind: null,
  is_server_admin: false,
  must_change_password: false,
  member_id: "",
  display_name: "",
  username: "",
  email: "",
  server_name: "Aether",
  csrf: "anonymous-token",
};
const admin = {
  authenticated: true,
  setup_required: false,
  kind: "admin",
  is_server_admin: true,
  must_change_password: false,
  member_id: "m-admin",
  display_name: "Admin",
  username: "admin@example.com",
  email: "admin@example.com",
  server_name: "North",
  csrf: "signed-in-token",
};
const workspace = {
  id: "w-1",
  name: "Payments",
  archived: false,
  owner_id: "m-owner",
  default_role: "viewer" as const,
};
const workspace2 = {
  id: "w-2",
  name: "Core",
  archived: false,
  owner_id: "m-owner",
  default_role: "viewer" as const,
};
const member = {
  id: "m-1",
  name: "Mira",
  email: "mira@example.com",
  disabled: false,
  must_change_password: false,
  is_server_admin: false,
};

const baseState: AdminState = {
  server: {
    name: "North",
    instance_id: "474ac806-16de-4b44-b42a-f04e3dec5a61",
    public_url: "http://localhost:8080",
    api_version: 1,
    two_factor_enabled: false,
    recovery_codes_remaining: 0,
    username: "admin@example.com",
    email: "admin@example.com",
    display_name: "Admin",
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
  input("Admin email", "admin@example.com");
  input("Display name (optional)", "Admin");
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
    {
      email: "admin@example.com",
      name: "Admin",
      password: "synthetic-password",
      server_name: "North",
    },
    guest.csrf,
  );

  click("Sign out");
  await screen.findByRole("button", { name: "Sign in" });
  expect(screen.queryByLabelText("Authenticator code")).toBeNull();
  input("Email or username", "admin@example.com");
  input("Password", "synthetic-password");
  click("Sign in");
  await screen.findByText("Payments");
  expectPost(
    6,
    "login",
    { email: "admin@example.com", password: "synthetic-password" },
    guest.csrf,
  );
});

it("allows a pre-upgrade administrator to sign in with a username", async () => {
  reply(guest);
  reply({});
  reply({ ...admin, username: "operator", email: "" });
  reply(baseState);
  render(<App />);

  const identifier = await screen.findByRole<HTMLInputElement>("textbox", { name: /^Email/ });
  fireEvent.change(identifier, { target: { value: "operator" } });
  expect(identifier.checkValidity()).toBe(true);
  input("Password", "synthetic-password");
  click("Sign in");
  await screen.findByText("Payments");
  expectPost(1, "login", { email: "operator", password: "synthetic-password" }, guest.csrf);
});

it("prompts for a 6-digit code or recovery code only when optional 2FA is enabled", async () => {
  reply(guest);
  reply({ error: "Enter your 6-digit authenticator code.", mfa_required: true }, 401);
  reply({ recovery_remaining: 9 });
  reply(admin);
  reply(baseState);

  render(<App />);
  await screen.findByRole("button", { name: "Sign in" });
  input("Email or username", "admin@example.com");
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
    { email: "admin@example.com", password: "synthetic-password", otp: "abc1234-xyz5678" },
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

it("adds a member with email, initial password, and initial workspace access in one dialog", async () => {
  await load();
  reply({ id: "m-2" });
  reply({});
  reply({
    ...baseState,
    members: [
      ...baseState.members,
      {
        id: "m-2",
        name: "Alex",
        email: "alex@example.com",
        disabled: false,
        must_change_password: true,
        is_server_admin: false,
      },
    ],
    memberships: [
      ...baseState.memberships,
      { member_id: "m-2", workspace_id: workspace.id, role: "editor" },
    ],
  });

  click("Members");
  click("Add member");
  let dialog = within(screen.getByRole("dialog"));
  let roleGroup = dialog.getByRole("group", { name: "Role for Payments" });
  expect(within(roleGroup).getAllByRole("button").map(button => button.textContent)).toEqual([
    "No access",
    "Viewer",
    "Editor",
  ]);
  expect(within(roleGroup).queryByRole("button", { name: /^Default/ })).toBeNull();
  expect(within(roleGroup).getByRole("button", { name: "Editor" }).getAttribute("aria-pressed")).toBe("true");
  fireEvent.click(within(roleGroup).getByRole("button", { name: "Viewer" }));
  fireEvent.click(dialog.getByRole("button", { name: "Cancel" }));
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  click("Add member");
  dialog = within(screen.getByRole("dialog"));
  roleGroup = dialog.getByRole("group", { name: "Role for Payments" });
  expect(within(roleGroup).getByRole("button", { name: "Editor" }).getAttribute("aria-pressed")).toBe("true");
  fireEvent.change(dialog.getByLabelText("Email"), {
    target: { value: "alex@example.com" },
  });
  fireEvent.change(dialog.getByLabelText("Display name (optional)"), {
    target: { value: "Alex" },
  });
  fireEvent.change(dialog.getByLabelText("Initial password"), {
    target: { value: "synthetic-password" },
  });
  expect((dialog.getByLabelText("Require password change on first sign-in") as HTMLInputElement).checked).toBe(true);
  fireEvent.click(dialog.getByRole("button", { name: "Add member" }));

  await screen.findByText("Alex");
  expectPost(2, "members", {
    email: "alex@example.com",
    name: "Alex",
    password: "synthetic-password",
    must_change_password: true,
  });
  expectPost(3, "access", {
    member_id: "m-2",
    workspace_id: workspace.id,
    role: "editor",
  });
});

it("defaults Add member initial access to Editor and sends Viewer or omits No access", async () => {
  const workspace3 = {
    id: "w-3",
    name: "Docs and Long Workspace Name",
    archived: false,
    owner_id: "m-owner",
    default_role: "viewer" as const,
  };
  const state: AdminState = {
    ...baseState,
    workspaces: [workspace, workspace2, workspace3],
  };
  await load(state);
  reply({ id: "m-2" });
  reply({});
  reply({
    ...state,
    members: [
      ...state.members,
      {
        id: "m-2",
        name: "Alex",
        email: "alex@example.com",
        disabled: false,
        must_change_password: true,
        is_server_admin: false,
      },
    ],
  });

  click("Members");
  click("Add member");
  const dialog = within(screen.getByRole("dialog"));
  for (const name of ["Payments", "Core", "Docs and Long Workspace Name"]) {
    const group = dialog.getByRole("group", { name: `Role for ${name}` });
    expect(within(group).getAllByRole("button").map(button => button.textContent)).toEqual([
      "No access",
      "Viewer",
      "Editor",
    ]);
    expect(within(group).queryByRole("button", { name: /^Default/ })).toBeNull();
    expect(within(group).getByRole("button", { name: "Editor" }).getAttribute("aria-pressed")).toBe("true");
  }
  fireEvent.change(dialog.getByLabelText("Email"), {
    target: { value: "alex@example.com" },
  });
  fireEvent.change(dialog.getByLabelText("Initial password"), {
    target: { value: "synthetic-password" },
  });
  fireEvent.click(
    within(dialog.getByRole("group", { name: "Role for Payments" })).getByRole("button", {
      name: "No access",
    }),
  );
  fireEvent.click(
    within(dialog.getByRole("group", { name: "Role for Core" })).getByRole("button", {
      name: "Viewer",
    }),
  );
  fireEvent.click(dialog.getByRole("button", { name: "Add member" }));

  await screen.findByText("Alex");
  expectPost(2, "members", {
    email: "alex@example.com",
    password: "synthetic-password",
    must_change_password: true,
  });
  expectPost(3, "access", {
    updates: [
      { member_id: "m-2", workspace_id: workspace2.id, role: "viewer" },
      { member_id: "m-2", workspace_id: workspace3.id, role: "editor" },
    ],
  });
});

it("excludes archived workspaces from Add member initial access and request", async () => {
  const archivedWorkspace = {
    id: "w-archived",
    name: "Archived Archive",
    archived: true,
    owner_id: "m-owner",
    default_role: "viewer" as const,
  };
  const state: AdminState = {
    ...baseState,
    workspaces: [workspace, archivedWorkspace],
  };
  await load(state);
  reply({ id: "m-2" });
  reply({});
  reply({
    ...state,
    members: [
      ...state.members,
      {
        id: "m-2",
        name: "Alex",
        email: "alex@example.com",
        disabled: false,
        must_change_password: true,
        is_server_admin: false,
      },
    ],
  });

  click("Members");
  click("Add member");
  const dialog = within(screen.getByRole("dialog"));
  expect(dialog.getByRole("group", { name: "Role for Payments" })).toBeTruthy();
  expect(dialog.queryByRole("group", { name: "Role for Archived Archive" })).toBeNull();
  fireEvent.change(dialog.getByLabelText("Email"), {
    target: { value: "alex@example.com" },
  });
  fireEvent.change(dialog.getByLabelText("Initial password"), {
    target: { value: "synthetic-password" },
  });
  fireEvent.click(dialog.getByRole("button", { name: "Add member" }));

  await screen.findByText("Alex");
  expectPost(2, "members", {
    email: "alex@example.com",
    password: "synthetic-password",
    must_change_password: true,
  });
  expectPost(3, "access", {
    member_id: "m-2",
    workspace_id: workspace.id,
    role: "editor",
  });
});

it("toggles the Add member password eye and hides initial access in Bulk add", async () => {
  await load();
  click("Members");
  click("Add member");
  const dialog = within(screen.getByRole("dialog"));
  const password = dialog.getByLabelText("Initial password") as HTMLInputElement;
  expect(password.type).toBe("password");
  fireEvent.click(dialog.getByRole("button", { name: "Show password" }));
  expect(password.type).toBe("text");
  expect(dialog.getByRole("button", { name: "Hide password" })).toBeTruthy();
  fireEvent.click(dialog.getByRole("button", { name: "Hide password" }));
  expect(password.type).toBe("password");
  expect(dialog.getByRole("button", { name: "Show password" })).toBeTruthy();
  expect(dialog.getByText("Initial workspace access")).toBeTruthy();
  fireEvent.click(dialog.getByRole("button", { name: "Bulk add" }));
  expect(dialog.queryByText("Initial workspace access")).toBeNull();
  expect(dialog.queryByRole("group", { name: "Role for Payments" })).toBeNull();
});

it("closes the dialog and shows a notice when workspace access fails after member creation", async () => {
  await load();
  reply({ id: "m-2" });
  reply({ error: "Workspace is archived." }, 409);
  reply({
    ...baseState,
    members: [
      ...baseState.members,
      {
        id: "m-2",
        name: "Alex",
        email: "alex@example.com",
        disabled: false,
        must_change_password: true,
        is_server_admin: false,
      },
    ],
  });

  click("Members");
  click("Add member");
  const dialog = within(screen.getByRole("dialog"));
  fireEvent.change(dialog.getByLabelText("Email"), {
    target: { value: "alex@example.com" },
  });
  fireEvent.change(dialog.getByLabelText("Display name (optional)"), {
    target: { value: "Alex" },
  });
  fireEvent.change(dialog.getByLabelText("Initial password"), {
    target: { value: "synthetic-password" },
  });
  fireEvent.click(dialog.getByRole("button", { name: "Add member" }));

  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  await waitFor(() =>
    expect(screen.getByRole("alert").textContent).toContain(
      'Member "Alex" added, but workspace access could not be saved: Workspace is archived. Use Access to retry.',
    ),
  );
  const alert = screen.getByRole("alert");
  fireEvent.click(within(alert).getByRole("button", { name: "Dismiss" }));
  expect(screen.queryByRole("alert")).toBeNull();
  expectPost(2, "members", {
    email: "alex@example.com",
    name: "Alex",
    password: "synthetic-password",
    must_change_password: true,
  });
  expectPost(3, "access", {
    member_id: "m-2",
    workspace_id: workspace.id,
    role: "editor",
  });
  expect(request.mock.calls[4][0]).toBe("/admin/api/state");
});

async function triggerAddMemberAccessWarning(stateWithAlex: AdminState) {
  await load();
  reply({ id: "m-2" });
  reply({ error: "Workspace is archived." }, 409);
  reply(stateWithAlex);

  click("Members");
  click("Add member");
  const dialog = within(screen.getByRole("dialog"));
  fireEvent.change(dialog.getByLabelText("Email"), {
    target: { value: "alex@example.com" },
  });
  fireEvent.change(dialog.getByLabelText("Display name (optional)"), {
    target: { value: "Alex" },
  });
  fireEvent.change(dialog.getByLabelText("Initial password"), {
    target: { value: "synthetic-password" },
  });
  fireEvent.click(dialog.getByRole("button", { name: "Add member" }));
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  await waitFor(() =>
    expect(screen.getByRole("alert").textContent).toContain(
      'Member "Alex" added, but workspace access could not be saved: Workspace is archived. Use Access to retry.',
    ),
  );
}

const stateWithAlex: AdminState = {
  ...baseState,
  members: [
    ...baseState.members,
    {
      id: "m-2",
      name: "Alex",
      email: "alex@example.com",
      disabled: false,
      must_change_password: true,
      is_server_admin: false,
    },
  ],
};

it("clears the partial-failure warning after a successful Access save for the same member", async () => {
  await triggerAddMemberAccessWarning(stateWithAlex);
  const alexCard = screen.getByText("Alex").closest(".entity-card") as HTMLElement;
  fireEvent.click(within(alexCard).getByRole("button", { name: "Access" }));
  const dialog = within(screen.getByRole("dialog"));
  fireEvent.click(
    within(dialog.getByRole("group", { name: "Role for Payments" })).getByRole("button", {
      name: "Viewer",
    }),
  );
  reply({});
  reply(stateWithAlex);
  fireEvent.click(dialog.getByRole("button", { name: "Save access" }));

  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  await waitFor(() => expect(screen.queryByRole("alert")).toBeNull());
  expectPost(5, "access", {
    member_id: "m-2",
    workspace_id: workspace.id,
    role: "viewer",
  });
  expect(request.mock.calls[6][0]).toBe("/admin/api/state");
});

it("keeps the partial-failure warning after an Access save for a different member", async () => {
  await triggerAddMemberAccessWarning(stateWithAlex);
  const miraCard = screen.getByText("Mira").closest(".entity-card") as HTMLElement;
  fireEvent.click(within(miraCard).getByRole("button", { name: "Access" }));
  const dialog = within(screen.getByRole("dialog"));
  fireEvent.click(
    within(dialog.getByRole("group", { name: "Role for Payments" })).getByRole("button", {
      name: "Editor",
    }),
  );
  reply({});
  reply(stateWithAlex);
  fireEvent.click(dialog.getByRole("button", { name: "Save access" }));

  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  expect(
    screen.getByRole("alert").textContent,
  ).toContain(
    'Member "Alex" added, but workspace access could not be saved: Workspace is archived. Use Access to retry.',
  );
  expectPost(5, "access", {
    member_id: member.id,
    workspace_id: workspace.id,
    role: "editor",
  });
  expect(request.mock.calls[6][0]).toBe("/admin/api/state");
});

it("chunks Add member access updates to at most 200 per request", () => {
  const updates = Array.from({ length: 401 }, (_, index) => ({
    member_id: "m-2",
    workspace_id: `w-${index}`,
    role: "editor" as const,
  }));
  const chunks = chunkAccessUpdates(updates);
  expect(chunks.map(chunk => chunk.length)).toEqual([200, 200, 1]);
  expect(chunks.flat()).toEqual(updates);
});

it("bulk-adds users from comma and newline input and reports skipped duplicates", async () => {
  await load();
  reply({
    created: [
      { id: "m-2", email: "alex@example.com", name: "Alex" },
      { id: "m-3", email: "sam@example.com", name: "sam" },
    ],
    skipped: ["mira@example.com"],
  });
  reply({
    ...baseState,
    members: [
      ...baseState.members,
      {
        id: "m-2",
        name: "Alex",
        email: "alex@example.com",
        disabled: false,
        must_change_password: true,
        is_server_admin: false,
      },
      {
        id: "m-3",
        name: "sam",
        email: "sam@example.com",
        disabled: false,
        must_change_password: true,
        is_server_admin: false,
      },
    ],
  });

  click("Members");
  click("Add member");
  const dialog = within(screen.getByRole("dialog"));
  fireEvent.click(dialog.getByRole("button", { name: "Bulk add" }));
  fireEvent.change(dialog.getByLabelText("Emails (comma or newline separated)"), {
    target: { value: "mira@example.com, Alex <alex@example.com>\nsam@example.com" },
  });
  expect(dialog.getByText("3 valid · 0 invalid")).toBeTruthy();
  fireEvent.change(dialog.getByLabelText("Initial password"), {
    target: { value: "shared-password" },
  });
  fireEvent.click(dialog.getByRole("button", { name: "Add 3 members" }));

  await screen.findByText(/Created 2 members/);
  expect(screen.getByText(/skipped 1 existing: mira@example.com/)).toBeTruthy();
  expectPost(2, "members/bulk", {
    users: [
      { email: "mira@example.com" },
      { email: "alex@example.com", name: "Alex" },
      { email: "sam@example.com" },
    ],
    initial_password: "shared-password",
    must_change_password: true,
  });
  fireEvent.click(within(screen.getByRole("dialog")).getByRole("button", { name: "Done" }));
  await screen.findByText("Alex");
});

it("resets a member password with a forced change flag", async () => {
  await load();
  reply({ id: member.id });
  reply(baseState);

  click("Members");
  click("Reset password");
  const dialog = within(screen.getByRole("dialog"));
  fireEvent.change(dialog.getByLabelText("Temporary password"), {
    target: { value: "temporary-password" },
  });
  fireEvent.click(dialog.getByRole("button", { name: "Reset password" }));

  await screen.findByText(/Password reset/);
  expectPost(2, "members", {
    id: member.id,
    password: "temporary-password",
    must_change_password: true,
  });
});

it("sets a workspace default access role when editing", async () => {
  await load();
  reply({ id: workspace.id });
  reply({
    ...baseState,
    workspaces: [{ ...workspace, default_role: "editor" }],
  });

  click("Workspaces");
  click("Edit");
  const dialog = within(screen.getByRole("dialog"));
  const group = dialog.getByRole("group", { name: "Default access" });
  fireEvent.click(within(group).getByRole("button", { name: "Editor" }));
  fireEvent.click(dialog.getByRole("button", { name: "Save changes" }));

  await screen.findByText("Workspace updated.");
  expectPost(2, "workspaces", {
    id: workspace.id,
    name: "Payments",
    default_role: "editor",
  });
});

it("offers No access, Viewer, and Editor without Default while keeping owners and server admins read-only", async () => {
  const serverAdmin = {
    id: "m-admin",
    name: "Root",
    email: "root@example.com",
    disabled: false,
    must_change_password: false,
    is_server_admin: true,
  };
  const owner = {
    id: "m-owner",
    name: "Owner",
    email: "owner@example.com",
    disabled: false,
    must_change_password: false,
    is_server_admin: false,
  };
  const state: AdminState = {
    ...baseState,
    members: [serverAdmin, owner, member],
    memberships: [{ workspace_id: workspace.id, member_id: member.id, role: null }],
  };
  await load(state);
  reply({});
  reply(state);

  click("Workspaces");
  click("Access");
  const dialog = within(screen.getByRole("dialog"));
  expect(dialog.getByText("Server admin · Editor")).toBeTruthy();
  expect(dialog.getByText("Owner · Editor")).toBeTruthy();
  expect(dialog.queryByRole("group", { name: "Role for Root" })).toBeNull();
  expect(dialog.queryByRole("group", { name: "Role for Owner" })).toBeNull();
  expect(dialog.queryByRole("button", { name: /^Default/ })).toBeNull();

  const group = dialog.getByRole("group", { name: "Role for Mira" });
  expect(within(group).getAllByRole("button").map(button => button.textContent)).toEqual([
    "No access",
    "Viewer",
    "Editor",
  ]);
  // A null membership inherits the collection default (Viewer) and is shown as that effective role.
  expect(within(group).getByRole("button", { name: "Viewer" }).getAttribute("aria-pressed")).toBe(
    "true",
  );
  fireEvent.click(within(group).getByRole("button", { name: "No access" }));
  expect(within(group).getByRole("button", { name: "No access" }).getAttribute("aria-pressed")).toBe(
    "true",
  );
  fireEvent.click(within(group).getByRole("button", { name: "Editor" }));
  expect(within(group).getByRole("button", { name: "Editor" }).getAttribute("aria-pressed")).toBe(
    "true",
  );
  fireEvent.click(dialog.getByRole("button", { name: "Save access" }));

  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  expectPost(2, "access", {
    member_id: member.id,
    workspace_id: workspace.id,
    role: "editor",
  });
});

it("defaults new workspaces to Editor and shows effective role pills for null memberships", async () => {
  const editorWorkspace = { ...workspace, default_role: "editor" as const };
  const state: AdminState = {
    ...baseState,
    workspaces: [editorWorkspace],
    memberships: [{ workspace_id: editorWorkspace.id, member_id: member.id, role: null }],
  };
  await load(state);
  reply({ id: "w-new" });
  reply({
    ...state,
    workspaces: [
      editorWorkspace,
      { id: "w-new", name: "New", archived: false, owner_id: null, default_role: "editor" },
    ],
  });

  click("Members");
  const memberCard = screen.getByText("Mira").closest(".entity-card") as HTMLElement;
  expect(within(memberCard).queryByText(/Default/)).toBeNull();
  expect(within(memberCard).getByText("Editor")).toBeTruthy();

  click("Workspaces");
  click("New workspace");
  const dialog = within(screen.getByRole("dialog"));
  const defaultGroup = dialog.getByRole("group", { name: "Default access" });
  expect(within(defaultGroup).getByRole("button", { name: "Editor" }).getAttribute("aria-pressed")).toBe(
    "true",
  );
  fireEvent.change(dialog.getByLabelText("Workspace name"), { target: { value: "New" } });
  fireEvent.click(dialog.getByRole("button", { name: "Create workspace" }));

  await screen.findByText("New");
  expectPost(2, "workspaces", { name: "New", default_role: "editor" });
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
    keys: [
      {
        id: "k-new",
        member_id: member.id,
        kind: "api_key",
        expires_at: issuedKey.expires_at,
        last_used_at: null,
        revoked: false,
      },
    ],
  });
  reply({});
  reply({
    ...baseState,
    keys: [
      {
        id: "k-new",
        member_id: member.id,
        kind: "api_key",
        expires_at: issuedKey.expires_at,
        last_used_at: null,
        revoked: true,
      },
    ],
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
      {
        id: "k-perm",
        member_id: member.id,
        kind: "api_key",
        expires_at: null,
        last_used_at: null,
        revoked: false,
      },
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

it("labels desktop sessions separately from manual API keys", async () => {
  await load({
    ...baseState,
    keys: [
      {
        id: "k-session",
        member_id: member.id,
        kind: "session",
        expires_at: null,
        last_used_at: null,
        revoked: false,
      },
    ],
  });
  click("API keys");
  await screen.findByText("Desktop session");
  expect(screen.queryByText("Replace key")).toBeNull();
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

it("hides reset password for the server administrator row", async () => {
  const serverAdmin = {
    id: "m-admin",
    name: "Root",
    email: "root@example.com",
    disabled: false,
    must_change_password: false,
    is_server_admin: true,
  };
  await load({ ...baseState, members: [serverAdmin, member] });
  click("Members");
  expect(screen.getAllByRole("button", { name: "Reset password" })).toHaveLength(1);
});

const memberSession = {
  authenticated: true,
  setup_required: false,
  kind: "member",
  is_server_admin: false,
  must_change_password: false,
  member_id: "m-1",
  display_name: "Mira",
  username: "mira@example.com",
  email: "mira@example.com",
  server_name: "North",
  csrf: "member-token",
};

const memberWorkspace = {
  id: "w-owned",
  name: "Payments",
  role: "editor" as const,
  revision: 0,
  default_role: "viewer" as const,
  is_admin: true,
  owner_id: "m-1",
};

const sharedWorkspace = {
  id: "w-shared",
  name: "Core",
  role: "viewer" as const,
  revision: 0,
  default_role: "viewer" as const,
  is_admin: false,
  owner_id: "m-other",
};

const memberState: MemberState = {
  server: { name: "North", public_url: "http://localhost:8080", api_version: 1 },
  member: {
    id: "m-1",
    name: "Mira",
    email: "mira@example.com",
    is_server_admin: false,
    must_change_password: false,
  },
  workspaces: [memberWorkspace, sharedWorkspace],
  keys: [
    {
      id: "k-1",
      label: "Laptop",
      kind: "api_key",
      expires_at: null,
      last_used_at: null,
      revoked: false,
      created_at: 100,
    },
    {
      id: "k-session",
      label: null,
      kind: "session",
      expires_at: null,
      last_used_at: null,
      revoked: false,
      created_at: 100,
    },
  ],
};

async function loadMember(
  session: typeof memberSession = memberSession,
  state: MemberState = memberState,
) {
  reply(session);
  reply(state);
  render(<App />);
  await screen.findByText("Payments");
}

it("member_console_shows_only_allowed_nav_and_hides_admin_actions", async () => {
  await loadMember();
  expect(screen.getByRole("button", { name: "Workspaces" })).toBeTruthy();
  expect(screen.getByRole("button", { name: "API keys" })).toBeTruthy();
  expect(screen.getByRole("button", { name: "Account" })).toBeTruthy();
  expect(screen.queryByRole("button", { name: "Members" })).toBeNull();
  expect(screen.queryByRole("button", { name: "Activity" })).toBeNull();
  expect(screen.queryByRole("button", { name: "Configuration" })).toBeNull();
  expect(screen.queryByRole("button", { name: /Archive|Restore/ })).toBeNull();
  expect(request.mock.calls[0][0]).toBe("/admin/api/session");
  expect(request.mock.calls[1][0]).toBe("/admin/api/me/state");
  expect(request.mock.calls.some(call => call[0] === "/admin/api/state")).toBe(false);

  const ownedCard = screen.getByText("Payments").closest(".entity-card") as HTMLElement;
  expect(within(ownedCard).getByRole("button", { name: "Access" })).toBeTruthy();
  expect(within(ownedCard).getByRole("button", { name: "Edit" })).toBeTruthy();
  const sharedCard = screen.getByText("Core").closest(".entity-card") as HTMLElement;
  expect(within(sharedCard).queryByRole("button", { name: "Access" })).toBeNull();
  expect(within(sharedCard).queryByRole("button", { name: "Edit" })).toBeNull();
  expect(within(ownedCard).getByText("Collection admin")).toBeTruthy();
});

it("member_forced_password_change_blocks_console_until_updated", async () => {
  reply({ ...memberSession, must_change_password: true });
  render(<App />);
  await screen.findByRole("button", { name: "Set new password" });
  expect(screen.queryByRole("button", { name: "Workspaces" })).toBeNull();
  expect(request).toHaveBeenCalledTimes(1);

  fireEvent.change(screen.getByLabelText("Current password"), {
    target: { value: "temporary-password" },
  });
  fireEvent.change(screen.getByLabelText("New password"), {
    target: { value: "new-password" },
  });
  fireEvent.change(screen.getByLabelText("Confirm new password"), {
    target: { value: "different-password" },
  });
  click("Set new password");
  expect(screen.getByRole("alert").textContent).toMatch(/do not match/);
  expect(request).toHaveBeenCalledTimes(1);

  fireEvent.change(screen.getByLabelText("New password"), { target: { value: "short" } });
  fireEvent.change(screen.getByLabelText("Confirm new password"), { target: { value: "short" } });
  click("Set new password");
  expect(screen.getByRole("alert").textContent).toMatch(/between 8 and 256/);
  expect(request).toHaveBeenCalledTimes(1);

  fireEvent.change(screen.getByLabelText("New password"), {
    target: { value: "new-password" },
  });
  fireEvent.change(screen.getByLabelText("Confirm new password"), {
    target: { value: "new-password" },
  });
  reply({ must_change_password: false });
  reply({ ...memberSession, csrf: "rotated-token" });
  reply(memberState);
  click("Set new password");
  await screen.findByText("Payments");
  const updatedBanner = (await screen.findByText("Password updated.")).closest(".banner") as HTMLElement;
  expect(updatedBanner.className).toContain("toast");
  expect(updatedBanner.className).not.toContain("alert");
  expectPost(
    1,
    "me/password",
    { current_password: "temporary-password", new_password: "new-password" },
    memberSession.csrf,
  );
  expect(request.mock.calls[2][0]).toBe("/admin/api/session");
  expect(request.mock.calls[3][0]).toBe("/admin/api/me/state");
});

it("member_forced_password_change_can_sign_out", async () => {
  reply({ ...memberSession, must_change_password: true });
  render(<App />);
  await screen.findByRole("button", { name: "Set new password" });
  reply({});
  reply(guest);
  click("Sign out");
  await screen.findByRole("button", { name: "Sign in" });
  expectPost(1, "logout", {}, memberSession.csrf);
});

it("member_workspace_create_edit_and_invite_unknown_email_error", async () => {
  await loadMember();
  click("New workspace");
  let dialog = within(screen.getByRole("dialog"));
  const defaultAccess = dialog.getByRole("group", { name: "Default access" });
  expect(within(defaultAccess).getByRole("button", { name: "Editor" }).getAttribute("aria-pressed")).toBe(
    "true",
  );
  fireEvent.change(dialog.getByLabelText("Workspace name"), { target: { value: "Billing" } });
  const created = {
    id: "w-billing",
    name: "Billing",
    role: "editor" as const,
    revision: 0,
    default_role: "editor" as const,
    is_admin: true,
    owner_id: "m-1",
  };
  reply(created);
  reply({ ...memberState, workspaces: [...memberState.workspaces, created] });
  fireEvent.click(dialog.getByRole("button", { name: "Create workspace" }));
  await screen.findByText("Billing");
  expectPost(2, "me/workspaces", { name: "Billing", default_role: "editor" }, memberSession.csrf);

  const ownedCard = screen.getByText("Payments").closest(".entity-card") as HTMLElement;
  fireEvent.click(within(ownedCard).getByRole("button", { name: "Edit" }));
  dialog = within(screen.getByRole("dialog"));
  fireEvent.change(dialog.getByLabelText("Workspace name"), {
    target: { value: "Payments API" },
  });
  fireEvent.click(
    within(dialog.getByRole("group", { name: "Default access" })).getByRole("button", {
      name: "Editor",
    }),
  );
  const edited = { ...memberWorkspace, name: "Payments API", default_role: "editor" as const };
  reply(edited);
  reply({
    ...memberState,
    workspaces: [
      edited,
      sharedWorkspace,
      { ...created, id: "w-billing", name: "Billing" },
    ],
  });
  fireEvent.click(dialog.getByRole("button", { name: "Save changes" }));
  await screen.findByText("Payments API");
  expectPost(
    4,
    "me/workspaces/w-owned",
    { name: "Payments API", default_role: "editor" },
    memberSession.csrf,
  );

  const editedCard = screen.getByText("Payments API").closest(".entity-card") as HTMLElement;
  const access = {
    workspace_id: "w-owned",
    default_role: "editor" as const,
    owner_id: "m-1",
    members: [
      {
        member_id: "m-1",
        name: "Mira",
        email: "mira@example.com",
        is_owner: true,
        is_server_admin: false,
        role_override: null,
        effective_role: "editor" as const,
      },
      {
        member_id: "m-admin",
        name: "Root",
        email: "root@example.com",
        is_owner: false,
        is_server_admin: true,
        role_override: null,
        effective_role: "editor" as const,
      },
    ],
  };
  reply(access);
  fireEvent.click(within(editedCard).getByRole("button", { name: "Access" }));
  dialog = within(screen.getByRole("dialog"));
  await dialog.findByText("Owner · Editor");
  expect(dialog.getByText("Server admin · Editor")).toBeTruthy();
  expect(dialog.queryByRole("group", { name: "Role for Mira" })).toBeNull();
  expect(dialog.queryByRole("group", { name: "Role for Root" })).toBeNull();
  expect(dialog.queryByRole("button", { name: /^Default/ })).toBeNull();
  const initialAccess = dialog.getByRole("group", { name: "Initial access" });
  expect(within(initialAccess).getAllByRole("button").map(button => button.textContent)).toEqual([
    "Viewer",
    "Editor",
  ]);
  expect(within(initialAccess).getByRole("button", { name: "Editor" }).getAttribute("aria-pressed")).toBe(
    "true",
  );
  expect(request.mock.calls[6][0]).toBe("/admin/api/me/workspaces/w-owned/members");

  fireEvent.change(dialog.getByLabelText("Invite email"), {
    target: { value: "nobody@example.com" },
  });
  reply(
    { error: "No user with that email. Ask your server admin to add them." },
    404,
  );
  fireEvent.click(dialog.getByRole("button", { name: "Invite" }));
  await dialog.findByText("No user with that email. Ask your server admin to add them.");
  expectPost(
    7,
    "me/workspaces/w-owned/members",
    { email: "nobody@example.com", role: "editor" },
    memberSession.csrf,
  );

  fireEvent.change(dialog.getByLabelText("Invite email"), {
    target: { value: "alex@example.com" },
  });
  const alexRow = {
    member_id: "m-2",
    name: "Alex",
    email: "alex@example.com",
    is_owner: false,
    is_server_admin: false,
    role_override: null,
    effective_role: "editor" as const,
  };
  reply(alexRow);
  reply(memberState);
  fireEvent.click(dialog.getByRole("button", { name: "Invite" }));
  await dialog.findByText("Alex");
  expectPost(
    8,
    "me/workspaces/w-owned/members",
    { email: "alex@example.com", role: "editor" },
    memberSession.csrf,
  );
  expect(dialog.queryByRole("group", { name: "Role for Mira" })).toBeNull();
  expect(dialog.queryByRole("group", { name: "Role for Root" })).toBeNull();

  const alexGroup = dialog.getByRole("group", { name: "Role for Alex" });
  expect(within(alexGroup).getAllByRole("button").map(button => button.textContent)).toEqual([
    "No access",
    "Viewer",
    "Editor",
  ]);
  expect(within(alexGroup).getByRole("button", { name: "Editor" }).getAttribute("aria-pressed")).toBe(
    "true",
  );
  reply({ ...alexRow, role_override: "viewer", effective_role: "viewer" });
  reply(memberState);
  fireEvent.click(within(alexGroup).getByRole("button", { name: "Viewer" }));
  await waitFor(() =>
    expect(within(alexGroup).getByRole("button", { name: "Viewer" }).getAttribute("aria-pressed")).toBe(
      "true",
    ),
  );
  expectPost(
    10,
    "me/workspaces/w-owned/members/m-2/role",
    { role: "viewer" },
    memberSession.csrf,
  );

  reply({});
  reply(memberState);
  fireEvent.click(within(alexGroup).getByRole("button", { name: "No access" }));
  await waitFor(() => expect(dialog.queryByText("Alex")).toBeNull());
  expectPost(12, "me/workspaces/w-owned/members/m-2/remove", {}, memberSession.csrf);
});

it("member_access_has_no_default_and_uses_effective_roles", async () => {
  const viewerWorkspace = { ...memberWorkspace, default_role: "viewer" as const };
  const state = {
    ...memberState,
    workspaces: [viewerWorkspace, sharedWorkspace],
    keys: [],
  };
  await loadMember(memberSession, state);
  const access = {
    workspace_id: "w-owned",
    default_role: "viewer" as const,
    owner_id: "m-1",
    members: [
      {
        member_id: "m-1",
        name: "Mira",
        email: "mira@example.com",
        is_owner: true,
        is_server_admin: false,
        role_override: null,
        effective_role: "editor" as const,
      },
      {
        member_id: "m-admin",
        name: "Root",
        email: "root@example.com",
        is_owner: false,
        is_server_admin: true,
        role_override: null,
        effective_role: "editor" as const,
      },
      {
        member_id: "m-2",
        name: "Alex",
        email: "alex@example.com",
        is_owner: false,
        is_server_admin: false,
        role_override: null,
        effective_role: "viewer" as const,
      },
    ],
  };
  reply(access);
  const card = screen.getByText("Payments").closest(".entity-card") as HTMLElement;
  fireEvent.click(within(card).getByRole("button", { name: "Access" }));
  const dialog = within(screen.getByRole("dialog"));
  await dialog.findByText("Owner · Editor");
  expect(dialog.queryByRole("button", { name: /^Default/ })).toBeNull();

  const initialAccess = dialog.getByRole("group", { name: "Initial access" });
  expect(within(initialAccess).getAllByRole("button").map(button => button.textContent)).toEqual([
    "Viewer",
    "Editor",
  ]);
  expect(within(initialAccess).getByRole("button", { name: "Viewer" }).getAttribute("aria-pressed")).toBe(
    "true",
  );

  const alexGroup = dialog.getByRole("group", { name: "Role for Alex" });
  expect(within(alexGroup).getAllByRole("button").map(button => button.textContent)).toEqual([
    "No access",
    "Viewer",
    "Editor",
  ]);
  // Stored role null inherits the collection default (Viewer) and shows Viewer selected.
  expect(within(alexGroup).getByRole("button", { name: "Viewer" }).getAttribute("aria-pressed")).toBe(
    "true",
  );

  reply({
    member_id: "m-2",
    name: "Alex",
    email: "alex@example.com",
    is_owner: false,
    is_server_admin: false,
    role_override: "editor" as const,
    effective_role: "editor" as const,
  });
  reply(state);
  fireEvent.click(within(alexGroup).getByRole("button", { name: "Editor" }));
  await waitFor(() =>
    expect(within(alexGroup).getByRole("button", { name: "Editor" }).getAttribute("aria-pressed")).toBe(
      "true",
    ),
  );
  expectPost(
    3,
    "me/workspaces/w-owned/members/m-2/role",
    { role: "editor" },
    memberSession.csrf,
  );
});

it("member_keys_page_manages_only_own_keys", async () => {
  await loadMember();
  click("API keys");
  await screen.findByText("Laptop");
  expect(screen.getByText("Desktop session")).toBeTruthy();
  const table = screen.getByRole("table", { name: "API keys" });
  expect(within(table).queryByText("Member")).toBeNull();
  expect(screen.queryByLabelText("Member")).toBeNull();

  fireEvent.click(screen.getAllByRole("button", { name: "Create API key" })[0]);
  let dialog = within(screen.getByRole("dialog"));
  fireEvent.change(dialog.getByLabelText("Label (optional)"), { target: { value: "CI" } });
  fireEvent.click(dialog.getByRole("button", { name: "30 days" }));
  const now = Math.floor(Date.now() / 1000);
  const issued = {
    key: "k-new.synthetic-secret",
    id: "k-new",
    label: "CI",
    expires_at: now + 30 * 86400,
    created_at: now,
  };
  reply(issued);
  fireEvent.click(dialog.getByRole("button", { name: "Create API key" }));
  await screen.findByText(issued.key);
  expectPost(2, "me/keys", { label: "CI", days: 30 }, memberSession.csrf);
  dialog = within(screen.getByRole("dialog"));
  reply({ ...memberState, keys: [...memberState.keys, { ...issued, kind: "api_key", revoked: false, last_used_at: null }] });
  fireEvent.click(dialog.getByRole("button", { name: "Done" }));
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  expect(request.mock.calls[3][0]).toBe("/admin/api/me/state");

  const laptopRow = screen.getByText("Laptop").closest("tr") as HTMLElement;
  fireEvent.click(within(laptopRow).getByRole("button", { name: "Revoke" }));
  dialog = within(screen.getByRole("dialog"));
  reply({});
  reply({
    ...memberState,
    keys: memberState.keys.map(key => (key.id === "k-1" ? { ...key, revoked: true } : key)),
  });
  fireEvent.click(dialog.getByRole("button", { name: "Revoke API key" }));
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  expectPost(4, "me/keys/revoke", { id: "k-1" }, memberSession.csrf);
});

it("member_account_page_changes_password_and_theme_without_server_config", async () => {
  await loadMember();
  click("Account");
  const name = screen.getByLabelText("Display name") as HTMLInputElement;
  const email = screen.getByLabelText("Email") as HTMLInputElement;
  expect(name.value).toBe("Mira");
  expect(name.readOnly).toBe(true);
  expect(email.value).toBe("mira@example.com");
  expect(email.readOnly).toBe(true);
  expect(screen.getByText("http://localhost:8080")).toBeTruthy();
  expect(screen.queryByText(/Server name/i)).toBeNull();
  expect(screen.queryByText(/Two-factor/i)).toBeNull();
  expect(screen.queryByRole("button", { name: /2FA/ })).toBeNull();

  const themeGroup = screen.getByRole("group", { name: "Theme" });
  fireEvent.click(within(themeGroup).getByRole("button", { name: "Light" }));
  expect(document.documentElement.getAttribute("data-theme")).toBe("light");
  expect(localStorage.getItem("aether_admin_theme")).toBe("light");

  fireEvent.change(screen.getByLabelText("Current password"), {
    target: { value: "old-password" },
  });
  fireEvent.change(screen.getByLabelText("New password"), {
    target: { value: "new-password" },
  });
  fireEvent.change(screen.getByLabelText("Confirm new password"), {
    target: { value: "new-password" },
  });
  reply({ must_change_password: false });
  reply({ ...memberSession, csrf: "rotated-token" });
  reply(memberState);
  click("Change password");
  const accountBanner = (await screen.findByText("Password updated.")).closest(".banner") as HTMLElement;
  expect(accountBanner.className).toContain("toast");
  expect(accountBanner.className).not.toContain("alert");
  expectPost(
    2,
    "me/password",
    { current_password: "old-password", new_password: "new-password" },
    memberSession.csrf,
  );
  expect(request.mock.calls[3][0]).toBe("/admin/api/session");
  expect(request.mock.calls[4][0]).toBe("/admin/api/me/state");
});
