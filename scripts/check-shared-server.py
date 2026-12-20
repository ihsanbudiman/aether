"""Check a fresh, disposable server in the GitHub Actions Compose job only.

After the restart check: python3 scripts/check-shared-server.py --disposable "$base" "$first"
Offline helper checks: python3 scripts/check-shared-server.py --self-test
"""
import base64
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
    details = {"username": "dev", "password": secrets.token_urlsafe(24), "server_name": "Local Lab"}
    owner = setup_admin(details)
    check(request("GET", "/v1/info")[2]["name"] == "Local Lab", "Server name did not update")
    request("POST", ADMIN + "workspaces", owner, {"name": "First workspace"})
    request("POST", ADMIN + "members", owner, {"name": "One member"})
    request("POST", ADMIN + "logout", owner, {})
    request("GET", ADMIN + "state", owner, expected=401)
    guest = session()
    request(
        "POST",
        ADMIN + "login",
        guest,
        {"username": "dev", "password": "not-the-password"},
        401,
    )
    _, headers, body = request(
        "POST",
        ADMIN + "login",
        guest,
        {"username": "dev", "password": details["password"]},
    )
    check(body == {} and cookie(headers, expect_secure=False)["Cookie"] != guest["Cookie"], "Login did not rotate")
    state = request("GET", ADMIN + "state", session(cookie(headers, expect_secure=False), signed_in=True))[2]
    check(
        len(state["workspaces"]) == len(state["members"]) == 1 and state["server"]["name"] == "Local Lab",
        "Local edits did not persist",
    )
    signed = session(cookie(headers, expect_secure=False), signed_in=True)
    member_id = state["members"][0]["id"]
    issued = request("POST", ADMIN + "keys", signed, {"member_id": member_id, "days": None})[2]
    check(issued["expires_at"] is None, "Non-expiring key should have null expires_at")
    bearer = {"Authorization": "Bearer " + issued["key"]}
    request("GET", WORKSPACES, bearer)
    request("POST", ADMIN + "revoke", signed, {"id": issued["id"]})
    request("GET", WORKSPACES, bearer, expected=401)


def smoke(instance):
    info = request("GET", "/v1/info")[2]
    check(
        info["instance_id"] == instance and info["name"] == "Test" and 1 in info["versions"],
        "Not the expected CI server",
    )
    credentials = dict(username="operator", password=secrets.token_urlsafe(24))
    admin = setup_admin(credentials)

    def change(route, expected=200, **fields):
        return request("POST", ADMIN + route, admin, fields, expected)[2]

    def state():
        return request("GET", ADMIN + "state", admin)[2]

    def issue():
        token = change("keys", member_id=member, days=1)["key"]
        return token.split(".")[0], {"Authorization": "Bearer " + token}

    change("settings", server_name="Test Renamed")
    check(request("GET", "/v1/info")[2]["name"] == "Test Renamed", "Settings update not live")
    change("workspaces", name="Sample")
    change("members", name="Tester")
    initial = state()
    [workspace] = initial["workspaces"]
    [person] = initial["members"]
    member = person["id"]
    path = WORKSPACES + "/" + str(uuid.UUID(workspace["id"]))
    access = dict(member_id=member, workspace_id=workspace["id"])
    old_id, old = issue()
    request("GET", WORKSPACES, admin, expected=401)
    request("GET", ADMIN + "state", old, expected=401)
    request("GET", ADMIN + "state", {**admin, **old}, expected=401)
    check(
        request("GET", WORKSPACES, old)[2]
        == {"member_id": member, "member_name": "Tester", "workspaces": []},
        "New member has unexpected access",
    )
    unknown = request("GET", WORKSPACES + "/" + str(uuid.uuid4()), old, expected=404)
    check(request("GET", path, old, expected=404)[2] == unknown[2], "Workspace existence leaked")
    change("access", updates=[{**access, "role": "editor"}])
    check(request("GET", WORKSPACES, old)[2]["workspaces"][0]["role"] == "editor", "Missing editor")
    new_id, new = issue()
    metadata = state()
    keys = {row["id"]: row for row in metadata["keys"]}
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
    events = [e for e in state()["activity"] if e["action"].startswith("item.")]
    check(
        len(events) == count and {e["result"] for e in events} == {f"revision {i}" for i in range(1, count + 1)},
        "Missing or duplicate item activity",
    )
    optional_two_factor(admin, credentials)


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
