"""Check a fresh, disposable server in the GitHub Actions Compose job only.

After the restart check: python3 scripts/check-shared-server.py --disposable "$base" "$first"
Offline helper checks: python3 scripts/check-shared-server.py --self-test
"""
import base64
import hashlib
import hmac
import http.client
import json
import os
import secrets
import sys
import threading
import time
import uuid
from concurrent.futures import ThreadPoolExecutor
from contextlib import closing
from http.cookies import SimpleCookie


ORIGIN = "https://ci.example"
LOCAL = "http://localhost:8080"
ADMIN = "/admin/api/"
WORKSPACES = "/v1/workspaces"


def check(condition, message):
    if not condition:
        raise SystemExit(message)


def disposable(args, env):
    return (
        len(args) == 3
        and args[:2] == ["--disposable", "http://127.0.0.1:8080"]
        and env.get("GITHUB_ACTIONS") == "true"
        and env.get("AETHER_PUBLIC_URL") == ORIGIN
        and env.get("AETHER_SERVER_NAME") == "Test"
    )


def request(method, path, headers=None, data=None, expected=200):
    # Pin the socket. Never follow redirects, use proxy settings or log response bodies.
    headers = dict(headers or {})
    if ORIGIN == LOCAL:
        headers.setdefault("Host", "localhost:8080")
    if data is not None:
        headers["Content-Type"] = "application/json"
        data = json.dumps(data).encode()
    client = http.client.HTTPConnection("127.0.0.1", 8080, timeout=15)
    with closing(client) as conn:
        conn.request(method, path, data, headers)
        reply = conn.getresponse()
        status = reply.status
        raw = reply.read()
    allowed = (expected,) if isinstance(expected, int) else expected
    check(status in allowed, f"{method} {path}: expected {allowed}, got {status}")
    check(reply.headers.get("Cache-Control") == "no-store", "Missing no-store policy")
    return status, reply.headers, json.loads(raw) if raw else None


def race(first, second):
    ready = threading.Barrier(2, timeout=10)

    def run(call):
        ready.wait()
        return call()

    with ThreadPoolExecutor(max_workers=2) as pool:
        return list(pool.map(run, [first, second]))


def totp(seed, step):
    mac = hmac.digest(base64.b32decode(seed), step.to_bytes(8, "big"), "sha1")
    offset = mac[-1] & 15
    number = int.from_bytes(mac[offset:offset + 4], "big") & 0x7fffffff
    return f"{number % 1000000:06d}"


def codes(seed):
    step = int(time.time() // 30)
    while True:
        time.sleep(max(0, step * 30 + 1 - time.time()))
        step = max(step, int(time.time() // 30))
        code = totp(seed, step)
        if code != totp(seed, step + 1):
            yield code
        step += 1


def cookie(headers, *, expect_secure=True):
    jar = SimpleCookie(headers["Set-Cookie"])
    value = jar["aether_admin"]
    check(
        bool(value["secure"]) is expect_secure
        and value["httponly"]
        and value["samesite"] == "Strict"
        and value["path"] == "/"
        and not value["domain"],
        "Unsafe session cookie",
    )
    return {"Cookie": f"{value.key}={value.value}"}


def session(previous=None, *, setup=False, signed_in=False):
    _, headers, body = request("GET", ADMIN + "session", previous)
    check(
        body["setup_required"] is setup and body["authenticated"] is signed_in,
        "Unexpected session state. Use a fresh CI database.",
    )
    expect_secure = ORIGIN.startswith("https://")
    jar = previous or cookie(headers, expect_secure=expect_secure)
    return {**jar, "Origin": ORIGIN, "X-CSRF-Token": body["csrf"]}


def forged_admin_headers():
    cookie_value = "A" * 43
    csrf = (
        base64.urlsafe_b64encode(
            hmac.new(cookie_value.encode(), b"admin csrf", hashlib.sha256).digest()
        )
        .decode()
        .rstrip("=")
    )
    return {
        "Cookie": f"aether_admin={cookie_value}",
        "Origin": ORIGIN,
        "X-CSRF-Token": csrf,
    }


def setup_admin(credentials):
    left, right = session(setup=True), session(setup=True)

    def attempt(headers):
        return request("POST", ADMIN + "setup", headers, credentials, (200, 403, 429)), headers

    results = race(lambda: attempt(left), lambda: attempt(right))
    winners = [entry for entry in results if entry[0][0] == 200]
    check(len(winners) == 1 and winners[0][0][2] == {}, "Expected exactly one setup winner")
    (_, headers, _), anonymous = winners[0]
    expect_secure = ORIGIN.startswith("https://")
    admin = session(cookie(headers, expect_secure=expect_secure), signed_in=True)
    check(admin["Cookie"] not in (left["Cookie"], right["Cookie"]), "Setup kept the old cookie")
    request("GET", ADMIN + "state", anonymous, expected=401)
    request("POST", ADMIN + "setup", session(), credentials, 403)
    for field in ("Origin", "X-CSRF-Token"):
        partial = {k: v for k, v in admin.items() if k != field}
        request("POST", ADMIN + "logout", partial, {}, 403)
    request("POST", ADMIN + "logout", dict(admin, Origin="https://other.invalid"), {}, 403)
    return admin


def optional_two_factor(admin, credentials):
    seed = request(
        "POST",
        ADMIN + "account/2fa/start",
        admin,
        {"current_password": credentials["password"]},
    )[2]["totp_secret"]
    generator = codes(seed)
    backup = request(
        "POST",
        ADMIN + "account/2fa/enable",
        admin,
        {"otp": next(generator)},
    )[2]["recovery_codes"]
    check(len(set(backup)) == 10, "Expected 10 recovery codes")

    # Password alone prompts for MFA without logging in.
    guest = session()
    _, _, prompt = request("POST", ADMIN + "login", guest, credentials, 401)
    check(prompt.get("mfa_required") is True, "Expected mfa_required flag")

    # Desktop login also requires the second factor while admin 2FA is enabled.
    _, _, desktop_prompt = request(
        "POST",
        "/v1/auth/login",
        None,
        {"email": credentials["email"], "password": credentials["password"]},
        401,
    )
    check(
        desktop_prompt.get("code") == "two_factor_required",
        "Desktop login did not require 2FA",
    )
    next_step = int(time.time() // 30) + 1
    _, _, desktop_session = request(
        "POST",
        "/v1/auth/login",
        None,
        {
            "email": credentials["email"],
            "password": credentials["password"],
            "otp": totp(seed, next_step),
        },
    )
    check(desktop_session.get("is_server_admin") is True, "Desktop 2FA login failed")
    desktop_headers = {"Authorization": "Bearer " + desktop_session["token"]}
    _, _, password_prompt = request(
        "POST",
        "/v1/account/password",
        desktop_headers,
        {
            "current_password": credentials["password"],
            "new_password": secrets.token_urlsafe(24),
        },
        401,
    )
    check(
        password_prompt.get("code") == "two_factor_required",
        "Desktop password change did not require 2FA",
    )

    # Recovery code logs in and consumes only that single code.
    _, headers, body = request(
        "POST", ADMIN + "login", guest, dict(credentials, otp=backup[0])
    )
    check(body.get("recovery_remaining") == 9, "Expected 9 recovery codes left")
    expect_secure = ORIGIN.startswith("https://")
    recovered = session(cookie(headers, expect_secure=expect_secure), signed_in=True)
    request("POST", ADMIN + "login", session(), dict(credentials, otp=backup[0]), 401)

    # Disable 2FA and confirm password-only login works again.
    request(
        "POST",
        ADMIN + "account/2fa/disable",
        recovered,
        {"current_password": credentials["password"]},
    )
    _, headers, _ = request("POST", ADMIN + "login", session(), credentials)
    session(cookie(headers, expect_secure=expect_secure), signed_in=True)


def mutation(action, item):
    return {"operation_id": str(uuid.uuid4()), "action": action, "item": item}


def write(key, path, body, base, expected=200):
    method = {"create": "PUT", "update": "PATCH", "delete": "DELETE", "restore": "PATCH"}[body["action"]]
    condition = {"If-None-Match": "*"} if base == 0 else {"If-Match": f'"{base}"'}
    return request(method, path, {**key, **condition}, body, expected)


def check_writes(workspace, old, new):
    items = workspace + "/items/"
    history = []

    def save(item_id, body, base, *, already_sent=False):
        path = items + item_id
        if not already_sent:
            write(old, path, body, base)
        _, headers, receipt = write(new, path, body, base)
        version = base + 1
        revision = len(history) + 1
        check(
            receipt == {"revision": revision, "version": version}
            and headers["ETag"] == f'"{version}"',
            "Incorrect retry receipt",
        )
        entry = request("GET", path, new)[2]
        check(
            entry["author"] == "Tester"
            and 0 < entry["saved_at"] <= time.time()
            and entry["id"] == item_id
            and entry["version"] == version
            and entry["item"] == body["item"],
            "Incorrect current item or deletion marker",
        )
        history.append((revision, body["action"], entry))

    parent, destination, child = (str(uuid.uuid4()) for _ in range(3))
    folder = {
        "id": parent,
        "parent_id": None,
        "name": "Source",
        "description": "",
        "auth": {"scheme": "none", "key": "", "value": ""},
        "kind": {"type": "folder"},
    }
    save(parent, mutation("create", folder), 0)
    save(destination, mutation("create", dict(folder, id=destination, name="Destination")), 0)
    item = dict(
        folder,
        id=child,
        parent_id=parent,
        name="Read",
        kind={
            "type": "http",
            "method": "GET",
            "url": "https://fixture.invalid/",
            "params": [],
            "headers": [],
            "graphql": False,
            "timeout": 0,
            "http_version": "Auto",
            "body": {"type": "empty"},
        },
    )
    path = items + child
    create = mutation("create", item)
    request("PUT", path, old, create, 428)
    unsafe = dict(item, auth={"scheme": "bearer", "key": "", "value": "literal-fixture"})
    write(old, path, mutation("create", unsafe), 0, 422)
    save(child, create, 0)
    write(old, path, dict(create, item=dict(item, name="Different")), 0, 409)

    edits = [mutation("update", dict(item, name=name)) for name in ("Left", "Right")]
    save(parent, mutation("update", dict(folder, name="Renamed")), 1)
    write(old, path, edits[0], "workspace-4", 400)
    replies = race(
        lambda: write(old, path, edits[0], 1, (200, 412)),
        lambda: write(new, path, edits[1], 1, (200, 412)),
    )
    statuses = [r[0] for r in replies]
    check(sorted(statuses) == [200, 412], "Concurrent edits need one winner and one stale save")
    winner, loser = edits[statuses.index(200)], edits[statuses.index(412)]
    save(child, winner, 1, already_sent=True)
    write(new, path, loser, 1, 412)
    write(new, path, loser, 2, 409)
    moved = dict(winner["item"], parent_id=destination)
    save(child, mutation("update", moved), 2)
    blocked = mutation("delete", None)
    write(old, items + destination, blocked, 1, 409)
    save(child, mutation("delete", None), 3)
    write(old, items + destination, blocked, 1, 409)
    write(new, path, mutation("create", moved), 0, 412)
    restore = mutation("restore", moved)
    save(child, restore, 4)
    write(new, path, mutation("update", moved), 5)
    check(
        write(new, path, create, 0)[2] == {"revision": 3, "version": 1},
        "Late replay returned a newer receipt",
    )
    _, headers, snapshot = request("GET", workspace, new)
    check(
        snapshot["revision"] == len(history)
        and len(snapshot["items"]) == 3
        and history[-1][2] in snapshot["items"]
        and history[3][2] in snapshot["items"],
        "A retry added a revision or lost an edit",
    )
    request("GET", workspace, {**new, "If-None-Match": headers["ETag"]}, expected=304)
    rows = request("GET", workspace + "/revisions", new)[2]
    check(
        [(r["revision"], r["action"], r["entry"]) for r in rows] == history[::-1]
        and all(r["author"] == "Tester" for r in rows),
        "Incorrect or duplicate history",
    )
    return path, restore, len(history)


def local_admin():
    check(request("GET", "/v1/info")[2]["name"] == "Aether", "Unexpected local server")
    details = {
        "email": "dev@example.com",
        "name": "Dev",
        "password": secrets.token_urlsafe(24),
        "server_name": "Local Lab",
    }
    owner = setup_admin(details)
    check(request("GET", "/v1/info")[2]["name"] == "Local Lab", "Server name did not update")
    request("POST", ADMIN + "workspaces", owner, {"name": "First workspace"})
    request(
        "POST",
        ADMIN + "members",
        owner,
        {"name": "One member", "email": "member@example.com"},
    )
    request("POST", ADMIN + "logout", owner, {})
    request("GET", ADMIN + "state", owner, expected=401)
    guest = session()
    request(
        "POST",
        ADMIN + "login",
        guest,
        {"email": "dev@example.com", "password": "not-the-password"},
        401,
    )
    _, headers, body = request(
        "POST",
        ADMIN + "login",
        guest,
        {"email": "dev@example.com", "password": details["password"]},
    )
    check(body == {} and cookie(headers, expect_secure=False)["Cookie"] != guest["Cookie"], "Login did not rotate")
    state = request("GET", ADMIN + "state", session(cookie(headers, expect_secure=False), signed_in=True))[2]
    check(
        len(state["workspaces"]) == 1
        and len(state["members"]) == 2
        and state["server"]["name"] == "Local Lab"
        and state["server"]["email"] == "dev@example.com",
        "Local edits did not persist",
    )
    signed = session(cookie(headers, expect_secure=False), signed_in=True)
    member_id = next(m["id"] for m in state["members"] if m["email"] == "member@example.com")
    issued = request("POST", ADMIN + "keys", signed, {"member_id": member_id, "days": None})[2]
    check(issued["expires_at"] is None, "Non-expiring key should have null expires_at")
    bearer = {"Authorization": "Bearer " + issued["key"]}
    request("GET", WORKSPACES, bearer)
    request("POST", ADMIN + "revoke", signed, {"id": issued["id"]})
    request("GET", WORKSPACES, bearer, expected=401)


def smoke(instance):
    info = request("GET", "/v1/info")[2]
    check(
        info["instance_id"] == instance
        and info["name"] == "Test"
        and 1 in info["versions"]
        and info.get("setup_required") is True,
        "Not the expected CI server",
    )
    credentials = {
        "email": "operator@example.com",
        "name": "Operator",
        "password": secrets.token_urlsafe(24),
    }
    admin = setup_admin(credentials)

    # Forged admin cookies pass CSRF but must fail before any Argon2 hashing.
    forged = forged_admin_headers()
    started = time.monotonic()
    request(
        "POST",
        ADMIN + "members",
        forged,
        {"email": "forged@example.com", "password": secrets.token_urlsafe(24)},
        401,
    )
    check(time.monotonic() - started < 1.0, "Forged member create hashed a password")
    started = time.monotonic()
    request(
        "POST",
        ADMIN + "members/bulk",
        forged,
        {
            "users": [
                {"email": f"forged{index}@example.com"} for index in range(50)
            ],
            "initial_password": secrets.token_urlsafe(24),
        },
        401,
    )
    check(time.monotonic() - started < 2.0, "Forged bulk create hashed passwords")

    def change(route, expected=200, **fields):
        return request("POST", ADMIN + route, admin, fields, expected)[2]

    def state():
        return request("GET", ADMIN + "state", admin)[2]

    # 1. Admin signs into the desktop API with the same email and password.
    _, _, admin_session = request(
        "POST",
        "/v1/auth/login",
        None,
        {"email": credentials["email"], "password": credentials["password"]},
    )
    check(
        admin_session["is_server_admin"] is True
        and admin_session["member_email"] == credentials["email"],
        "Admin desktop login failed",
    )
    admin_bearer = {"Authorization": "Bearer " + admin_session["token"]}
    request("GET", WORKSPACES, admin_bearer)

    admin_member = next(
        row for row in state()["members"] if row.get("is_server_admin") is True
    )
    request(
        "POST",
        ADMIN + "members",
        admin,
        {"id": admin_member["id"], "email": "hijack@example.com"},
        409,
    )
    request(
        "POST",
        ADMIN + "members",
        admin,
        {"id": admin_member["id"], "password": secrets.token_urlsafe(24)},
        409,
    )

    change("settings", server_name="Test Renamed")
    check(request("GET", "/v1/info")[2]["name"] == "Test Renamed", "Settings update not live")
    change("workspaces", name="Sample")
    initial = state()
    [workspace] = initial["workspaces"]
    workspace_id = workspace["id"]
    path = WORKSPACES + "/" + str(uuid.UUID(workspace_id))

    # 2. Create one member directly and two in bulk with a shared initial password.
    tester_password = secrets.token_urlsafe(24)
    single = request(
        "POST",
        ADMIN + "members",
        admin,
        {
            "name": "Tester",
            "email": "tester@example.com",
            "password": tester_password,
            "must_change_password": False,
        },
    )[2]
    member = single["id"]
    bulk_password = secrets.token_urlsafe(24)
    bulk = request(
        "POST",
        ADMIN + "members/bulk",
        admin,
        {
            "users": [
                {"email": "tester@example.com"},
                {"email": "bulk1@example.com", "name": "Bulk One"},
                {"email": "bulk2@example.com"},
            ],
            "initial_password": bulk_password,
            "must_change_password": True,
        },
    )[2]
    check(
        len(bulk["created"]) == 2 and bulk["skipped"] == ["tester@example.com"],
        "Bulk creation did not skip the existing email",
    )
    bulk1_id = next(c["id"] for c in bulk["created"] if c["email"] == "bulk1@example.com")
    bulk2_id = next(c["id"] for c in bulk["created"] if c["email"] == "bulk2@example.com")

    # 3. Bulk-created user must change password before creating/reading collections.
    _, _, b1_session = request(
        "POST",
        "/v1/auth/login",
        None,
        {"email": "bulk1@example.com", "password": bulk_password},
    )
    check(b1_session["must_change_password"] is True, "Bulk user should change password")
    b1 = {"Authorization": "Bearer " + b1_session["token"]}
    request("GET", WORKSPACES, b1)
    request(
        "POST",
        WORKSPACES,
        b1,
        {"name": "Blocked", "default_role": "viewer"},
        403,
    )
    request("GET", path, b1, expected=403)
    request("GET", "/v1/account/keys", b1, expected=403)
    request("POST", "/v1/account/keys", b1, {"label": "nope"}, 403)
    new_b1_password = secrets.token_urlsafe(24)
    request(
        "POST",
        "/v1/account/password",
        b1,
        {"current_password": bulk_password, "new_password": new_b1_password},
        204,
    )

    # 4. Regular user creates a collection with default viewer access.
    created_ws = request(
        "POST",
        WORKSPACES,
        b1,
        {"name": "Team Collection", "default_role": "viewer"},
        201,
    )[2]
    check(
        created_ws["role"] == "editor"
        and created_ws["is_admin"] is True
        and created_ws["default_role"] == "viewer",
        "Creator should be collection admin",
    )
    team_id = created_ws["id"]
    team_path = WORKSPACES + "/" + str(uuid.UUID(team_id))

    # 5. Server admin sees and can edit the user-created collection without an invite.
    admin_workspaces = request("GET", WORKSPACES, admin_bearer)[2]["workspaces"]
    check(
        any(
            row["id"] == team_id and row["role"] == "editor" and row["is_admin"]
            for row in admin_workspaces
        ),
        "Server admin did not see the user collection",
    )
    folder = {
        "id": str(uuid.uuid4()),
        "parent_id": None,
        "name": "Admin Folder",
        "description": "",
        "auth": {"scheme": "none", "key": "", "value": ""},
        "kind": {"type": "folder"},
    }
    write(
        admin_bearer,
        team_path + "/items/" + folder["id"],
        mutation("create", folder),
        0,
    )

    # 6. Creator invites a colleague with the default role; viewer writes fail.
    _, _, b2_session = request(
        "POST",
        "/v1/auth/login",
        None,
        {"email": "bulk2@example.com", "password": bulk_password},
    )
    b2 = {"Authorization": "Bearer " + b2_session["token"]}
    new_b2_password = secrets.token_urlsafe(24)
    request(
        "POST",
        "/v1/account/password",
        b2,
        {"current_password": bulk_password, "new_password": new_b2_password},
        204,
    )
    invited = request(
        "POST",
        team_path + "/members",
        b1,
        {"email": "bulk2@example.com", "role": None},
    )[2]
    check(
        invited["effective_role"] == "viewer" and invited["role_override"] is None,
        "Invite did not inherit default viewer",
    )
    b2_workspaces = request("GET", WORKSPACES, b2)[2]["workspaces"]
    check(
        any(row["id"] == team_id and row["role"] == "viewer" for row in b2_workspaces),
        "Invited collection missing for colleague",
    )
    # Admin console transition from Default (NULL role) to an explicit role must work.
    change(
        "access",
        member_id=bulk2_id,
        workspace_id=team_id,
        role="viewer",
    )
    check(
        any(
            row["id"] == team_id and row["role"] == "viewer"
            for row in request("GET", WORKSPACES, b2)[2]["workspaces"]
        ),
        "Admin console could not set explicit role from Default",
    )
    change(
        "access",
        member_id=bulk2_id,
        workspace_id=team_id,
        role="default",
    )
    colleague_item_id = str(uuid.uuid4())
    colleague_item = dict(folder, id=colleague_item_id, name="Colleague")
    write(
        b2,
        team_path + "/items/" + colleague_item_id,
        mutation("create", colleague_item),
        0,
        403,
    )

    # 7. Explicit editor override lets the colleague write.
    request(
        "PATCH",
        team_path + "/members/" + bulk2_id,
        b1,
        {"role": "editor"},
    )
    write(
        b2,
        team_path + "/items/" + colleague_item_id,
        mutation("create", colleague_item),
        0,
    )

    # 8. Changing the default to editor and clearing the override keeps editor; removal hides it.
    request("PATCH", team_path, b1, {"default_role": "editor"})
    reset = request(
        "PATCH",
        team_path + "/members/" + bulk2_id,
        b1,
        {"role": None},
    )[2]
    check(reset["effective_role"] == "editor", "Cleared override did not inherit editor")
    check(
        any(
            row["id"] == team_id and row["role"] == "editor"
            for row in request("GET", WORKSPACES, b2)[2]["workspaces"]
        ),
        "Colleague did not inherit new default editor",
    )
    request("DELETE", team_path + "/members/" + bulk2_id, b1, expected=204)
    request("GET", team_path, b2, expected=404)

    # Self-service API keys: create/list/revoke own key, never see another user's key.
    self_key = request(
        "POST",
        "/v1/account/keys",
        b1,
        {"label": "laptop", "days": None},
        201,
    )[2]
    check(
        self_key["key"].startswith(self_key["id"] + ".") and self_key["expires_at"] is None,
        "Unexpected self-service key response",
    )
    self_bearer = {"Authorization": "Bearer " + self_key["key"]}
    request("GET", WORKSPACES, self_bearer)
    keys_list = request("GET", "/v1/account/keys", b1)[2]
    key_row = next(row for row in keys_list if row["id"] == self_key["id"])
    check(
        key_row["label"] == "laptop"
        and key_row["kind"] == "api_key"
        and key_row["revoked"] is False
        and "verifier" not in key_row,
        "Unexpected self-service key listing",
    )
    check(
        self_key["key"].split(".")[1] not in json.dumps(keys_list),
        "Key list exposed a secret",
    )
    b1_session_id = b1_session["token"].split(".")[0]
    b1_row = next(row for row in keys_list if row["id"] == b1_session_id)
    check(
        b1_row["kind"] == "session" and b1_row.get("current") is True,
        "Current session not clearly marked in key list",
    )
    check(
        key_row.get("current") is False,
        "Manual key created by the session was marked current",
    )
    # Listing with a manual API key marks that key current and the session not current.
    self_keys = request("GET", "/v1/account/keys", self_bearer)[2]
    self_row = next(row for row in self_keys if row["id"] == self_key["id"])
    self_session_row = next(row for row in self_keys if row["id"] == b1_session_id)
    check(
        self_row.get("current") is True
        and self_session_row.get("current") is False,
        "Manual API key was not marked current for its own request",
    )
    # Logging out a session removes it from the list, while active sessions stay.
    _, _, extra_session = request(
        "POST",
        "/v1/auth/login",
        None,
        {"email": "bulk1@example.com", "password": new_b1_password},
    )
    extra_id = extra_session["token"].split(".")[0]
    extra_headers = {"Authorization": "Bearer " + extra_session["token"]}
    extra_keys = request("GET", "/v1/account/keys", extra_headers)[2]
    check(
        any(
            row["id"] == extra_id
            and row["kind"] == "session"
            and row.get("current") is True
            for row in extra_keys
        ),
        "New login session was not marked current",
    )
    request("POST", "/v1/auth/logout", extra_headers, expected=204)
    after_session_logout = request("GET", "/v1/account/keys", b1)[2]
    check(
        all(row["id"] != extra_id for row in after_session_logout),
        "Revoked session stayed in the key list",
    )
    b2_keys = request("GET", "/v1/account/keys", b2)[2]
    check(all(row["id"] != self_key["id"] for row in b2_keys), "Saw another user's key")
    request("DELETE", "/v1/account/keys/" + self_key["id"], b2, expected=404)
    # Disconnecting/logging out an API key must not revoke the manual key.
    request("POST", "/v1/auth/logout", self_bearer, expected=204)
    request("GET", WORKSPACES, self_bearer)
    request("DELETE", "/v1/account/keys/" + self_key["id"], b1, expected=204)
    revoked_keys = request("GET", "/v1/account/keys", b1)[2]
    revoked_row = next(row for row in revoked_keys if row["id"] == self_key["id"])
    check(
        revoked_row["kind"] == "api_key" and revoked_row["revoked"] is True,
        "Revoked manual API key disappeared or lost its revoked flag",
    )
    request("GET", WORKSPACES, self_bearer, expected=401)

    # 9. Existing admin API-key flow, workspace sync and optional 2FA still pass.
    def issue():
        token = change("keys", member_id=member, days=1)["key"]
        return token.split(".")[0], {"Authorization": "Bearer " + token}

    access = dict(member_id=member, workspace_id=workspace_id)
    old_id, old = issue()
    request("GET", WORKSPACES, admin, expected=401)
    request("GET", ADMIN + "state", old, expected=401)
    request("GET", ADMIN + "state", {**admin, **old}, expected=401)
    tester_ws = request("GET", WORKSPACES, old)[2]
    check(
        tester_ws["member_id"] == member
        and tester_ws["member_name"] == "Tester"
        and tester_ws["member_email"] == "tester@example.com"
        and tester_ws["workspaces"] == [],
        "New member has unexpected access",
    )
    unknown = request("GET", WORKSPACES + "/" + str(uuid.uuid4()), old, expected=404)
    check(request("GET", path, old, expected=404)[2] == unknown[2], "Workspace existence leaked")
    change("access", updates=[{**access, "role": "editor"}])
    check(
        request("GET", WORKSPACES, old)[2]["workspaces"][0]["role"] == "editor",
        "Missing editor",
    )
    new_id, new = issue()
    metadata = state()
    keys = {
        row["id"]: row
        for row in metadata["keys"]
        if row["member_id"] == member and row["kind"] == "api_key"
    }
    check(
        len(keys) == 2
        and time.time() < keys[old_id]["expires_at"] <= time.time() + 901
        and keys[new_id]["expires_at"] - keys[old_id]["expires_at"] == 86400 - 900,
        "Replacement did not limit the overlap to 15 minutes",
    )
    check(
        all(h["Authorization"].split(".")[-1] not in json.dumps(metadata) for h in (old, new)),
        "Admin state exposed a key secret",
    )
    item, restore, count = check_writes(path, old, new)
    change("keys", 409, member_id=member, days=1)
    change("revoke", id=old_id)
    write(old, item, restore, 4, 401)
    write(new, item, restore, 4)
    change("access", role="viewer", **access)
    check(request("GET", WORKSPACES, new)[2]["workspaces"][0]["role"] == "viewer", "Missing viewer")
    check(len(request("GET", path + "/revisions", new)[2]) == count, "Viewer lost history")
    write(new, item, mutation("delete", None), 5, 403)
    write(new, item, restore, 4, 403)
    change("access", role=None, **access)
    request("GET", path, new, expected=404)
    write(new, item, restore, 4, 404)
    events = [
        e
        for e in state()["activity"]
        if e["action"].startswith("item.") and e["target"] == workspace_id
    ]
    check(
        len(events) == count
        and {e["result"] for e in events} == {f"revision {i}" for i in range(1, count + 1)},
        "Missing or duplicate item activity",
    )
    # Concurrent password changes with the same old password: only one wins.
    def change_race(new_password):
        return request(
            "POST",
            "/v1/account/password",
            b2,
            {"current_password": new_b2_password, "new_password": new_password},
            (204, 409, 422),
        )[0]

    race_passwords = ["race-one-password", "race-two-password"]
    statuses = sorted(
        race(
            lambda: change_race(race_passwords[0]),
            lambda: change_race(race_passwords[1]),
        )
    )
    check(
        statuses[0] == 204 and statuses[1] in (409, 422),
        "Concurrent password change allowed two winners",
    )
    request(
        "POST",
        "/v1/auth/login",
        None,
        {"email": "bulk2@example.com", "password": new_b2_password},
        401,
    )
    winners = 0
    for candidate in race_passwords:
        try:
            request(
                "POST",
                "/v1/auth/login",
                None,
                {"email": "bulk2@example.com", "password": candidate},
            )
            winners += 1
        except SystemExit:
            pass
    check(winners == 1, "Exactly one concurrent password should work")

    optional_two_factor(
        admin,
        {"email": credentials["email"], "password": credentials["password"]},
    )


def self_test():
    from unittest.mock import patch

    seed = "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ"
    for stamp, code in [(59, "287082"), (1111111109, "081804"), (1234567890, "005924")]:
        check(totp(seed, stamp // 30) == code, "RFC 6238 vector failed")
    with patch("time.time", return_value=59) as clock, patch("time.sleep") as wait:
        generator = codes(seed)
        check(next(generator) == "287082", "Wrong initial time step")
        check(next(generator) == totp(seed, 2), "Reused a time step")
        wait.assert_called_with(2)
        clock.return_value = 125
        check(next(generator) == totp(seed, 4), "Did not skip an expired code")
    env = dict(GITHUB_ACTIONS="true", AETHER_PUBLIC_URL=ORIGIN, AETHER_SERVER_NAME="Test")
    args = ["--disposable", "http://127.0.0.1:8080", str(uuid.uuid4())]
    check(disposable(args, env), "CI configuration rejected")
    for unsafe in [args[1:], [args[0], "http://127.0.0.1:8080@example.invalid", args[2]]]:
        check(not disposable(unsafe, env), "Unsafe destination accepted")
    for field in env:
        check(not disposable(args, dict(env, **{field: ""})), "Missing CI guard")


if __name__ == "__main__":
    try:
        if sys.argv[1:] == ["--self-test"]:
            self_test()
            print("Offline helper checks passed")
        elif sys.argv[1:] == ["--disposable-local"]:
            check(os.environ.get("GITHUB_ACTIONS") == "true", "Refusing to run outside disposable CI")
            ORIGIN = LOCAL
            local_admin()
            print("Local admin checks passed")
        else:
            check(disposable(sys.argv[1:], os.environ), "Refusing to run outside disposable CI")
            smoke(str(uuid.UUID(sys.argv[3])))
            print("Shared server checks passed")
    except Exception as error:
        raise SystemExit(f"Server check failed: {type(error).__name__}") from None
