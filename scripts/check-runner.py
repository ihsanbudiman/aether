"""Exercise the actual rune-run binary against a private HTTP fixture."""
import http.server
import json
import os
import subprocess
import sys
import tempfile
import threading
import unittest
from pathlib import Path


CUSTOM_METHOD = "Search.v2+" + "MiXeD-" * 9


class Fixture(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        self.server.methods.append(self.command)
        self.server.cookies.append(self.headers.get("Cookie"))
        self.server.team_keys.append(self.headers.get("X-Team"))
        self.server.calls.append((self.path, self.headers.get("Authorization")))
        body = b"fixture-response-only"
        self.send_response(409 if self.path == "/check/two" else 200)
        self.send_header("Content-Type", "text/plain")
        self.send_header("Set-Cookie", "sid=fixture-cookie-only; Path=/")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_POST(self):
        self.rfile.read(int(self.headers.get("Content-Length", 0)))
        self.do_GET()

    def log_message(self, *_):
        pass


setattr(Fixture, "do_" + CUSTOM_METHOD, Fixture.do_GET)


class RunnerTests(unittest.TestCase):
    binary = Path("target/release/rune-run")

    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        server = http.server.HTTPServer(("127.0.0.1", 0), Fixture)
        self.addCleanup(server.server_close)
        self.calls = server.calls = []
        self.methods = server.methods = []
        self.cookies = server.cookies = []
        self.team_keys = server.team_keys = []
        thread = threading.Thread(target=server.serve_forever, args=(0.02,), daemon=True)
        thread.start()
        self.addCleanup(thread.join)
        self.addCleanup(server.shutdown)
        self.base = f"http://127.0.0.1:{server.server_port}"
        self.collection = {
            "info": {"name": "Smoke"},
            "variable": [{"key": "id", "value": "default"}],
            "item": [
                {"name": step, "request": {"method": "GET", "url": self.base + "/" + step + "/{{id}}"}}
                for step in ("start", "check")
            ],
        }

    def invoke(self, code, *args, rows=None):
        config = self.root / "collection.json"
        config.write_text(json.dumps(self.collection))
        command = [self.binary.resolve(), config, *args]
        if rows is not None:
            dataset = self.root / "rows.json"
            dataset.write_text(json.dumps(rows))
            command.extend(["--data", dataset])
        workspace = self.root / "workspace"
        result = subprocess.run(
            command, cwd=self.root, capture_output=True, text=True, timeout=15,
            env={**os.environ, "NO_PROXY": "*", "no_proxy": "*", "RUNNER_TOKEN": "env-only",
                 "RUNE_API_DATA_DIR": str(workspace)},
        )
        self.assertFalse(workspace.exists())
        for private in (self.base, "fixture-response-only", "fixture-cookie-only",
                        "env-only", "dataset-only", "needle-only"):
            self.assertNotIn(private, result.stdout + result.stderr)
        self.assertEqual(result.returncode, code, result)
        self.assertEqual(result.stdout if code == 2 else result.stderr, "")
        report = json.loads(result.stderr if code == 2 else result.stdout)
        self.assertEqual(report["tool"], "rune-run")
        self.assertIs(report["passed"], code == 0)
        return report

    def test_status_failure_continues_in_iteration_order(self):
        report = self.invoke(1, "--expect-status", "200", rows=[{"id": "one"}, {"id": "two"}])
        self.assertEqual([path for path, _ in self.calls], [
            "/start/one", "/check/one", "/start/two", "/check/two",
        ])
        self.assertEqual(self.cookies, [None] * 4)
        self.assertEqual(report["summary"], {"executions": 4, "failed": 1, "passed": 3})
        self.assertEqual([r["status"] for r in report["results"]], [200, 200, 200, 409])
        self.assertFalse(report["stopped_early"])

    def test_dataset_cycles_with_inherited_auth_and_no_implicit_status_assertion(self):
        self.collection["auth"] = {
            "type": "bearer", "bearer": [{"key": "token", "value": "{{token}}"}],
        }
        rows = [{"id": "two", "token": "dataset-only-1"}, {"token": "dataset-only-2"}]
        report = self.invoke(0, "--iterations=3", "--expect-body-contains", "fixture-response-only", rows=rows)
        self.assertEqual(self.calls, [
            (f"/{step}/{value}", f"Bearer dataset-only-{token}")
            for value, token in [("two", 1), ("default", 2), ("two", 1)]
            for step in ("start", "check")
        ])
        self.assertEqual(report["summary"]["passed"], 6)
        self.assertEqual(report["results"][1]["status"], 409)

    def test_csv_quoted_fields_and_invalid_rows_are_private(self):
        self.collection["auth"] = {
            "type": "bearer", "bearer": [{"key": "token", "value": "{{token}}"}],
        }
        path = self.root / "rows.csv"
        path.write_bytes(b'id,token,note\r\none,dataset-only,"a,b\nnext"\r\n')
        self.invoke(0, "--data", path)
        self.assertEqual(self.calls, [("/start/one", "Bearer dataset-only"),
                                      ("/check/one", "Bearer dataset-only")])
        self.calls.clear()
        for invalid in ("id,id\none,dataset-only", "id,token\none,dataset-only\ntwo"):
            path.write_text(invalid)
            self.invoke(2, "--data", path)
            self.assertEqual(self.calls, [])

    def test_bail_stops_both_requests_and_iterations(self):
        report = self.invoke(
            1, "--bail", "--iterations", "2", "--expect-status=200-299",
            "--expect-body-contains", "fixture-response-only", "--expect-body-contains", "needle-only",
        )
        self.assertEqual(self.calls, [("/start/default", None)])
        self.assertTrue(report["stopped_early"])
        self.assertEqual(report["summary"], {"executions": 1, "failed": 1, "passed": 0})
        self.assertEqual([a["passed"] for a in report["results"][0]["assertions"]], [True, True, False])

    def test_missing_variable_ignores_process_environment_and_imported_script(self):
        self.collection["event"] = [{"listen": "prerequest", "script": {
            "exec": ["pm.variables.set('RUNNER_TOKEN', 'from-script');"],
        }}]
        self.collection["item"][0]["request"]["url"] = self.base + "/{{RUNNER_TOKEN}}"
        report = self.invoke(1)
        self.assertEqual(self.calls, [("/check/default", None)])
        self.assertIsNone(report["results"][0]["status"])
        self.assertIn("RUNNER_TOKEN", report["results"][0]["error"])
        self.assertTrue(any("script" in warning.lower() for warning in report["warnings"]))

    def test_report_matches_case_sensitive_extension_method_on_wire(self):
        self.collection["item"][0]["request"]["method"] = CUSTOM_METHOD
        report = self.invoke(0)
        self.assertEqual(self.methods, [CUSTOM_METHOD, "GET"])
        self.assertEqual([row["method"] for row in report["results"]], self.methods)

    def test_json_bom_is_recognized_before_csv_detection(self):
        path = self.root / "rows.json"
        path.write_text('[{"id":"two"}]', encoding="utf-8-sig")
        report = self.invoke(0, "--data", path)
        self.assertEqual(self.calls, [("/start/two", None), ("/check/two", None)])
        self.assertEqual(report["dataset"]["rows"], 1)

    def test_duplicate_dataset_keys_are_rejected_before_any_request(self):
        path = self.root / "rows.json"
        for duplicate in ("id", " id ", r"\u0069d"):
            path.write_text('[{"id":"first"},{"id":"next","' + duplicate + '":"dataset-only"}]')
            report = self.invoke(2, "--data", path)
            self.assertIn("row 2", report["error"])
            self.assertEqual(self.calls, [])

    def test_bail_on_last_request_skips_nothing(self):
        report = self.invoke(1, "--bail", "--expect-status", "200", rows=[{"id": "two"}])
        self.assertEqual(len(self.calls), 2)
        self.assertFalse(report["stopped_early"])

    def test_file_uploads_fail_before_sending_incomplete_requests(self):
        for item, body in zip(self.collection["item"], [
            {"mode": "file", "file": {"src": "dataset-only"}},
            {"mode": "formdata", "formdata": [
                {"key": "note", "type": "text", "value": "hello"},
                {"key": "doc", "type": "file", "src": "dataset-only"},
            ]},
        ]):
            item["request"].update(method="POST", body=body)
        report = self.invoke(1)
        self.assertEqual(self.calls, [])
        for result in report["results"]:
            self.assertIsNone(result["status"])
            self.assertIn("file uploads", result["error"])

    def test_explicitly_disabled_upload_keeps_enabled_form_fields(self):
        self.collection["item"][0]["request"].update(method="POST", body={
            "mode": "formdata", "formdata": [
                {"key": "note", "type": "text", "value": "hello"},
                {"key": "doc", "type": "file", "src": "dataset-only", "disabled": True},
            ],
        })
        self.invoke(0)
        self.assertEqual(self.methods, ["POST", "GET"])

    def test_malformed_reference_fails_without_echoing_query_credentials(self):
        self.collection["item"] = [{"name": "Damaged", "request": {
            "url": self.base + "/?x={{oops&password=dataset-only&next={{ok}}",
        }}]
        report = self.invoke(1)
        self.assertEqual(self.calls, [])
        self.assertIn("variable reference", report["results"][0]["error"])

    def test_form_credentials_withhold_variables_even_when_the_field_is_omitted(self):
        self.collection["variable"] = [{"key": "pin", "value": "dataset-only"}]
        for mode in ("urlencoded", "formdata"):
            for value, disabled in (("{{pin}}", True), ("prefix{{pin}}", False), ("{{pin}}suffix", True)):
                with self.subTest(mode=mode, value=value, disabled=disabled):
                    self.collection["item"] = [{"name": "Form", "request": {
                        "url": self.base + "/?debug={{pin}}", "method": "POST",
                        "body": {"mode": mode, mode: [
                            {"key": "password", "value": value, "disabled": disabled},
                            {"key": "note", "value": "ok"},
                        ]},
                    }}]
                    report = self.invoke(1)
                    self.assertEqual(self.calls, [])
                    self.assertIn("pin", report["results"][0]["error"])

    def test_disabled_raw_query_and_noauth_keep_credentials_off_wire(self):
        self.collection["auth"] = {
            "type": "apikey", "apikey": {"key": "X-Team", "value": "{{parent}}", "in": "query"},
        }
        self.collection["variable"] = [{"key": "tag", "value": "a+b&c"}]
        self.collection["item"] = [{"name": "Public", "request": {
            "auth": {"type": "noauth"},
            "header": [{"key": "Authorization", "value": "Custom {{pin}}"}],
            "url": {
                "raw": self.base + "/?q=x&%74oken=dataset-only&X-Team=dataset-only&q=%7B%7Btag%7D%7D",
                "query": [{"key": "q", "value": "x", "disabled": True},
                          {"key": "%74oken", "value": "dataset-only"},
                          {"key": "X-Team", "value": "dataset-only"},
                          {"key": "q", "value": "{{tag}}"}],
            },
        }}]
        self.invoke(0)
        self.assertEqual(self.calls, [("/?q=a%2Bb%26c", None)])

    def test_large_dataset_execution_limit_precedes_traffic(self):
        report = self.invoke(2, rows=[{}] * 50001)
        self.assertIn("executions", report["error"])
        self.assertEqual(self.calls, [])

    def test_nested_noauth_removes_ancestor_key_and_keeps_query_escapes(self):
        self.collection["auth"] = {
            "type": "apikey", "apikey": {"key": "X-Team", "value": "{{parent}}", "in": "header"},
        }
        self.collection["item"] = [{"name": "Public", "auth": {"type": "noauth"}, "item": [
            {"name": "List", "request": {
                "header": [{"key": "x-team", "value": "dataset-only"}],
                "url": {"raw": self.base + "/?a=old&sort%5B%5D=a%2Fb",
                        "query": [{"key": "a", "value": "new", "disabled": True},
                                  {"key": "sort%5B%5D", "value": "a%2Fb"},
                                  {"key": "z", "value": "off", "disabled": True}]},
            }},
        ]}]
        self.invoke(0)
        self.assertEqual(self.calls, [("/?sort%5B%5D=a%2Fb", None)])
        self.assertEqual(self.team_keys, [None])

    def test_discarded_auth_variables_cannot_reappear_in_a_query(self):
        self.collection["variable"] = [{"key": "pin", "value": "dataset-only"}]
        self.collection["item"] = [{"name": "Example", "request": {
            "url": self.base + "/?debug={{pin}}",
            "auth": {"type": "oauth2", "oauth2": [{"key": "accessToken", "value": "{{pin}}"}]},
        }}]
        report = self.invoke(1)
        self.assertIn("pin", report["results"][0]["error"])
        self.assertEqual(self.calls, [])

    def test_invalid_later_row_rejected_before_any_send(self):
        report = self.invoke(2, rows=[{"id": "one"}, {"id": ["dataset-only"]}])
        self.assertIn("dataset", report["error"])
        self.assertEqual(self.calls, [])


if __name__ == "__main__":
    if len(sys.argv) > 1 and not sys.argv[1].startswith("-"):
        RunnerTests.binary = Path(sys.argv.pop(1))
    unittest.main(verbosity=2)
