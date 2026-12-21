import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { App } from "../src/App";
import type { AdminState } from "../src/types";

// Keep the UI chunking flow small and fast: the production chunk size (200) is
// covered by the pure chunkAccessUpdates unit test in admin.test.tsx.
vi.mock("../src/utils", async importOriginal => {
  const actual = await importOriginal<typeof import("../src/utils")>();
  return {
    ...actual,
    chunkAccessUpdates: (
      updates: Parameters<typeof actual.chunkAccessUpdates>[0],
      size = 2,
    ) => actual.chunkAccessUpdates(updates, size),
  };
});

const request = vi.fn<typeof fetch>();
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

const workspaces = [
  { id: "w-1", name: "Payments", archived: false, owner_id: "m-owner", default_role: "viewer" as const },
  { id: "w-2", name: "Core", archived: false, owner_id: "m-owner", default_role: "viewer" as const },
  { id: "w-3", name: "Docs", archived: false, owner_id: "m-owner", default_role: "viewer" as const },
];

const state: AdminState = {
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
  workspaces,
  members: [
    {
      id: "m-1",
      name: "Mira",
      email: "mira@example.com",
      disabled: false,
      must_change_password: false,
      is_server_admin: false,
    },
  ],
  memberships: [],
  keys: [],
  activity: [],
};

const stateWithAlex: AdminState = {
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
};

beforeEach(() => {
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
  vi.unstubAllGlobals();
  request.mockReset();
});

function reply(data: unknown, status = 200) {
  request.mockResolvedValueOnce(Response.json(data, { status }));
}

async function load() {
  reply(admin);
  reply(state);
  render(<App />);
  await screen.findByText("Payments");
}

function expectPost(index: number, path: string, body: object) {
  const [url, init] = request.mock.calls[index];
  expect(url).toBe("/admin/api/" + path);
  expect(JSON.parse(String(init?.body))).toEqual(body);
}

async function openAddMember() {
  fireEvent.click(screen.getByRole("button", { name: "Members" }));
  fireEvent.click(screen.getByRole("button", { name: "Add member" }));
  const dialog = within(screen.getByRole("dialog"));
  fireEvent.change(dialog.getByLabelText("Email"), { target: { value: "alex@example.com" } });
  fireEvent.change(dialog.getByLabelText("Display name (optional)"), {
    target: { value: "Alex" },
  });
  fireEvent.change(dialog.getByLabelText("Initial password"), {
    target: { value: "synthetic-password" },
  });
  return dialog;
}

it("sends Add member access updates in chunks for more than one chunk", async () => {
  await load();
  reply({ id: "m-2" });
  reply({});
  reply({});
  reply(stateWithAlex);
  const dialog = await openAddMember();
  fireEvent.click(dialog.getByRole("button", { name: "Add member" }));

  await screen.findByText("Alex");
  expectPost(2, "members", {
    email: "alex@example.com",
    name: "Alex",
    password: "synthetic-password",
    must_change_password: true,
  });
  const calls = request.mock.calls;
  expect(calls[3][0]).toBe("/admin/api/access");
  expect(calls[4][0]).toBe("/admin/api/access");
  expect(JSON.parse(String(calls[3][1]?.body))).toEqual({
    updates: [
      { member_id: "m-2", workspace_id: "w-1", role: "editor" },
      { member_id: "m-2", workspace_id: "w-2", role: "editor" },
    ],
  });
  expect(JSON.parse(String(calls[4][1]?.body))).toEqual({
    member_id: "m-2",
    workspace_id: "w-3",
    role: "editor",
  });
  expect(calls[5][0]).toBe("/admin/api/state");
});

it("reports a partial workspace access failure after an earlier chunk was saved", async () => {
  await load();
  reply({ id: "m-2" });
  reply({});
  reply({ error: "Workspace is archived." }, 409);
  reply(stateWithAlex);
  const dialog = await openAddMember();
  fireEvent.click(dialog.getByRole("button", { name: "Add member" }));

  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  await waitFor(() =>
    expect(screen.getByRole("alert").textContent).toContain(
      'Member "Alex" added, but some workspace access could not be saved: Workspace is archived. Use Access to retry.',
    ),
  );
  const calls = request.mock.calls;
  expect(calls[3][0]).toBe("/admin/api/access");
  expect(calls[4][0]).toBe("/admin/api/access");
  expect(JSON.parse(String(calls[3][1]?.body))).toEqual({
    updates: [
      { member_id: "m-2", workspace_id: "w-1", role: "editor" },
      { member_id: "m-2", workspace_id: "w-2", role: "editor" },
    ],
  });
  expect(JSON.parse(String(calls[4][1]?.body))).toEqual({
    member_id: "m-2",
    workspace_id: "w-3",
    role: "editor",
  });
  expect(calls[5][0]).toBe("/admin/api/state");
});
