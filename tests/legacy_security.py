"""Targeted compatibility checks for the retained legacy entry point."""
import contextlib
import io
import json
import os
from pathlib import Path
import runpy
import tempfile
import unittest

LEGACY = runpy.run_path(str(Path(__file__).resolve().parents[1] / "askai"), run_name="askai_legacy")


class LegacySecurityTests(unittest.TestCase):
    def test_shared_rust_config(self):
        config = json.loads((Path(__file__).resolve().parents[1] / "askai.config.json").read_text())
        settings = LEGACY["validate_settings"](config)
        self.assertEqual(settings["backend"], "agy")
        self.assertEqual(settings["netrc_machine"], "askai-api")

    def test_legacy_lan_requires_token_and_opt_in(self):
        with contextlib.redirect_stderr(io.StringIO()):
            self.assertEqual(LEGACY["serve_http"]("0.0.0.0", 0, None, LEGACY["DEFAULTS"]), 2)
            self.assertEqual(LEGACY["serve_http"]("0.0.0.0", 0, "fixture-token", LEGACY["DEFAULTS"]), 2)

    def test_explicit_empty_legacy_token_rejected(self):
        import subprocess
        import sys
        env = dict(os.environ)
        env.pop("ASKAI_TOKEN", None)
        with tempfile.TemporaryDirectory() as directory:
            env.update(HOME=directory, XDG_CONFIG_HOME=directory)
            result = subprocess.run([sys.executable, str(Path(__file__).resolve().parents[1] / "askai"),
                                     "--serve", "--host", "127.0.0.1", "--port", "0", "--token", ""],
                                    env=env, capture_output=True, timeout=5)
        self.assertEqual(result.returncode, 2)
        self.assertIn(b"must not be empty", result.stderr)

    def test_terminal_escape_and_mixed_trace_redaction(self):
        self.assertEqual(LEGACY["sanitize_terminal"]("A\x1b[31mB\x1b]52;c;fixture\x07C"), "ABC")
        with tempfile.TemporaryDirectory() as directory:
            trace = Path(directory) / "log"
            LEGACY["append_raw_log"](trace, {"stdout": 'banner\n{"token":"fixture-secret"}'})
            self.assertNotIn("fixture-secret", trace.read_text())

    def test_endpoint_rejects_embedded_credentials(self):
        with self.assertRaises(ValueError):
            LEGACY["normalize_chat_url"]("https://user:password@example.invalid/v1")
        self.assertEqual(LEGACY["normalize_chat_url"]("https://example.invalid/v1?version=1"),
                         "https://example.invalid/v1/chat/completions?version=1")

    def test_trace_redacts_and_protects_file(self):
        with tempfile.TemporaryDirectory() as directory:
            trace = Path(directory) / "trace.jsonl"
            secret = "fixture-api-credential"
            LEGACY["append_raw_log"](trace, {"answer": f"echo {secret}", "token": "private"}, (secret,))
            log = trace.read_text()
            self.assertNotIn(secret, log)
            self.assertNotIn("private", log)
            if os.name == "posix":
                self.assertEqual(trace.stat().st_mode & 0o777, 0o600)


if __name__ == "__main__":
    unittest.main()
