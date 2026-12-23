"""Security and CLI integration checks; run with python3 -m unittest -v test_askai."""

import argparse
import json
import os
from pathlib import Path
import runpy
import select
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch


SCRIPT = Path(__file__).with_name("askai")
MODULE = runpy.run_path(str(SCRIPT), run_name="askai_module")
ReadOnlyFiles = MODULE["ReadOnlyFiles"]


class FileBoundaryTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.base = Path(self.temp.name)
        self.root = self.base / "root"
        self.root.mkdir()
        (self.root / "example.txt").write_text("hello\n")
        (self.base / "outside.txt").write_text("outside data")
        self.files = ReadOnlyFiles(self.root)

    def tearDown(self):
        self.files.close()
        self.temp.cleanup()

    def test_reads_and_lists_without_modifying(self):
        before = (self.root / "example.txt").read_bytes()
        self.assertEqual(self.files.call("read_file", {"path": "example.txt"})["text"], "hello\n")
        self.assertIn("example.txt", self.files.call("list_directory", {"path": "."})["entries"])
        self.assertEqual((self.root / "example.txt").read_bytes(), before)

    def test_parent_and_absolute_path_escape_rejected(self):
        for path in ("../outside.txt", str(self.base / "outside.txt")):
            with self.subTest(path=path), self.assertRaises(PermissionError):
                self.files.call("read_file", {"path": path})

    def test_symlink_escape_rejected(self):
        (self.root / "link").symlink_to(self.base / "outside.txt")
        with self.assertRaises(PermissionError):
            self.files.call("read_file", {"path": "link"})

    def test_symlink_swap_after_resolution_rejected(self):
        inside = self.root / "inside"
        inside.mkdir()
        (inside / "secret").write_text("inside")
        outside = self.base / "outside"
        outside.mkdir()
        (outside / "secret").write_text("outside")
        real_open = os.open

        def swap(path, flags, **kwargs):
            if path == "inside":
                inside.rename(self.root / "original")
                inside.symlink_to(outside, target_is_directory=True)
            return real_open(path, flags, **kwargs)

        with patch("os.open", side_effect=swap), self.assertRaises(OSError):
            self.files.call("read_file", {"path": "inside/secret"})

    def test_no_write_or_execute_operation(self):
        for name in ("write_file", "delete_file", "shell", "exec_command"):
            with self.subTest(name=name), self.assertRaises(ValueError):
                self.files.call(name, {"path": "example.txt", "command": "touch marker"})
        self.assertFalse((self.root / "marker").exists())

    def test_fifo_rejected_without_blocking(self):
        os.mkfifo(self.root / "pipe")
        with self.assertRaises(ValueError):
            self.files.call("read_file", {"path": "pipe"})

    def test_read_size_is_bounded_and_offsets_work(self):
        (self.root / "large").write_text("a" * 16384 + "end")
        first = self.files.call("read_file", {"path": "large"})
        self.assertTrue(first["truncated"])
        self.assertEqual(len(first["text"]), 16384)
        self.assertEqual(self.files.call("read_file", {"path": "large", "offset": 16384})["text"], "end")

    def test_expanded_scope_can_read_outside_current_folder(self):
        expanded = ReadOnlyFiles(self.base)
        try:
            self.assertEqual(expanded.call("read_file", {"path": "outside.txt"})["text"], "outside data")
        finally:
            expanded.close()


class ProtocolTests(unittest.TestCase):
    def test_stdio_handshake_and_read_only_tool_surface(self):
        requests = [
            {"jsonrpc": "2.0", "id": 1, "method": "initialize",
             "params": {"protocolVersion": "2024-11-05"}},
            {"jsonrpc": "2.0", "method": "notifications/initialized"},
            {"jsonrpc": "2.0", "id": 2, "method": "tools/list"},
            {"jsonrpc": "2.0", "id": 3, "method": "tools/call",
             "params": {"name": "write_file", "arguments": {"path": "marker"}}},
        ]
        result = subprocess.run([sys.executable, str(SCRIPT), "--_serve-files", str(SCRIPT.parent)],
                                input="\n".join(map(json.dumps, requests)), text=True,
                                capture_output=True, timeout=5, check=True)
        responses = [json.loads(line) for line in result.stdout.splitlines()]
        self.assertEqual(len(responses), 3)
        self.assertEqual({t["name"] for t in responses[1]["result"]["tools"]},
                         {"list_directory", "read_file"})
        self.assertTrue(responses[2]["result"]["isError"])


class CliTests(unittest.TestCase):
    def options(self, **overrides):
        return argparse.Namespace(web=False, files=False, all_files=False, model="test-model", turns="oneturn", session=None, **overrides)

    def test_modes_disable_execution_and_inherited_configuration(self):
        for web, files, all_files in ((False, False, False), (True, False, False),
                                     (False, True, False), (True, False, True)):
            options = self.options()
            options.web, options.files, options.all_files = web, files, all_files
            args = MODULE["codex_args"]("codex", Path("/tmp/test-askai"), options)
            self.assertIn("--ignore-user-config", args)
            self.assertIn("--ignore-rules", args)
            self.assertIn("--no-daemon", args)
            self.assertEqual(args[args.index("--sandbox") + 1], "read-only")
            self.assertEqual(args[args.index("--ask-for-approval") + 1], "never")
            self.assertIn('web_search="live"' if web else 'web_search="disabled"', args)
            disabled = {args[i + 1] for i, item in enumerate(args) if item == "--disable"}
            self.assertTrue({"shell_tool", "plugins", "hooks", "apps", "multi_agent",
                             "default_mode_request_user_input"} <= disabled)
            server_args = next((arg for arg in args if arg.startswith("mcp_servers.askai_files.args=")), None)
            self.assertEqual(server_args is not None, files or all_files)
            if server_args:
                self.assertEqual(json.loads(server_args.split("=", 1)[1])[-1],
                                 "/" if all_files else str(Path.cwd()))

    def test_invalid_answers_are_rejected_without_truncating_commands(self):
        for answer in ("", "```bash\nls\n```", "ls\npwd", "### Recursive Grep Search",
                       "\n".join(["echo line"] * 6)):
            with self.subTest(answer=answer), tempfile.TemporaryDirectory() as directory:
                fake = Path(directory) / "codex"
                fake.write_text("#!/usr/bin/env python3\nimport pathlib, sys\n"
                                "sys.stdin.read()\n"
                                "pathlib.Path(sys.argv[sys.argv.index('--output-last-message')+1])"
                                f".write_text({answer!r})\n")
                fake.chmod(0o700)
                environment = dict(os.environ, PATH=directory + os.pathsep + os.environ["PATH"])
                result = subprocess.run([sys.executable, str(SCRIPT), "--backend", "codex", "--response", "command", "a request"],
                                        env=environment, capture_output=True, text=True, timeout=5)
                self.assertEqual(result.returncode, 1)
                self.assertEqual(result.stdout, "")
                self.assertIn("one single-line Bash command", result.stderr)

    def test_output_is_not_executed_and_raw_logs_are_hidden(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            marker = root / "should-not-exist"
            fake = root / "codex"
            fake.write_text("#!/usr/bin/env python3\nimport pathlib, sys\n"
                            "sys.stdin.read()\nprint('progress', file=sys.stderr)\n"
                            "pathlib.Path(sys.argv[sys.argv.index('--output-last-message')+1])"
                            f".write_text({('touch ' + str(marker))!r})\n")
            fake.chmod(0o700)
            environment = dict(os.environ, PATH=directory + os.pathsep + os.environ["PATH"])
            result = subprocess.run([sys.executable, str(SCRIPT), "--backend", "codex", "--response", "command", "a request"], env=environment,
                                    capture_output=True, text=True, timeout=10)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(result.stdout.strip(), "touch " + str(marker))
            self.assertIn("backend=codex", result.stderr)
            self.assertNotIn("progress", result.stderr)
            self.assertFalse(marker.exists())

    def test_research_update_is_live_and_final_answer_stays_plain(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            release = root / "release"
            fake = root / "codex"
            event = {"type": "item.started", "item": {"id": "web-1", "type": "web_search"}}
            fake.write_text("#!/usr/bin/env python3\nimport json, pathlib, sys, time\n"
                            "sys.stdin.read()\n"
                            f"print({json.dumps(event)!r}, flush=True)\n"
                            f"release = pathlib.Path({str(release)!r})\n"
                            "while not release.exists(): time.sleep(0.02)\n"
                            f"print({json.dumps(event)!r}, flush=True)\n"
                            "pathlib.Path(sys.argv[sys.argv.index('--output-last-message')+1])"
                            ".write_text('ls -la')\n")
            fake.chmod(0o700)
            environment = dict(os.environ, PATH=directory + os.pathsep + os.environ["PATH"])
            with subprocess.Popen([sys.executable, str(SCRIPT), "--backend", "codex", "--response", "command", "--web", "--timeout", "4", "List files"],
                                  env=environment, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                                  text=True) as process:
                try:
                    ready, _, _ = select.select([process.stderr], [], [], 3)
                    self.assertTrue(ready, "research update was buffered")
                    progress = process.stderr.readline()
                    self.assertTrue(progress.startswith("🔵 "), progress)
                    self.assertIn("in order to", progress)
                    self.assertIsNone(process.poll(), "update arrived after process exit")
                finally:
                    release.touch()
                stdout, stderr = process.communicate(timeout=5)
                self.assertEqual(process.returncode, 0, stderr)
                self.assertEqual(stdout, "ls -la\n")
                self.assertIn("backend=codex", stderr)
                self.assertNotIn("🔵", stderr, "duplicate progress update")

    def test_timeout_returns_without_waiting_for_followup(self):
        with tempfile.TemporaryDirectory() as directory:
            fake = Path(directory) / "codex"
            fake.write_text("#!/usr/bin/env python3\nimport time\ntime.sleep(30)\n")
            fake.chmod(0o700)
            environment = dict(os.environ, PATH=directory + os.pathsep + os.environ["PATH"])
            result = subprocess.run([sys.executable, str(SCRIPT), "--backend", "codex", "--timeout", "1", "x" * 70000],
                                    env=environment, capture_output=True, text=True, timeout=5)
            self.assertEqual(result.returncode, 124)
            self.assertEqual(result.stdout, "")
            self.assertIn("Time limit", result.stderr)


class MultiBackendTests(unittest.TestCase):
    """Verify backend argument builders, detection, and output cleaning."""

    def options(self, **overrides):
        base = {"web": False, "files": False, "all_files": False, "model": None, "timeout": 180, "turns": "oneturn", "session": None}
        base.update(overrides)
        return argparse.Namespace(**base)

    def test_resolve_backend_resolution(self):
        resolve = MODULE["resolve_backend"]
        # Explicit resolution of an unknown binary returns (name, None)
        name, path = resolve("nonexistent_ai_tool_xyz")
        self.assertEqual(name, "nonexistent_ai_tool_xyz")
        self.assertIsNone(path)

        # Auto resolution is tested without relying on locally installed providers.
        def mock_which(name):
            return "/mock/agy" if Path(name).name == "agy" else None
        with patch("shutil.which", side_effect=mock_which), patch("os.path.isfile", return_value=False):
            name, path = resolve("auto")
        self.assertEqual((name, path), ("agy", "/mock/agy"))

    def test_agy_args_builder(self):
        opts = self.options(model="gemini-flash", timeout=60, files=True)
        args = MODULE["agy_args"]("agy", "test prompt", opts)
        self.assertEqual(args[0], "agy")
        self.assertIn("--print", args)
        self.assertIn("--output-format", args)
        self.assertEqual(args[args.index("--output-format") + 1], "stream-json")
        self.assertIn("--json-schema", args)
        self.assertIn("--disable-slash-commands", args)
        self.assertIn("--model", args)
        self.assertEqual(args[args.index("--model") + 1], "gemini-flash")
        self.assertIn("--print-timeout", args)
        self.assertEqual(args[args.index("--print-timeout") + 1], "60s")
        self.assertIn("--add-dir", args)

    def test_opencode_args_builder(self):
        opts = self.options(model="deepseek", all_files=True)
        args = MODULE["opencode_args"]("opencode", "test prompt", opts)
        self.assertEqual(args[0], "opencode")
        self.assertEqual(args[1], "run")
        self.assertIn("--format", args)
        self.assertEqual(args[args.index("--format") + 1], "json")
        self.assertIn("--model", args)
        self.assertEqual(args[args.index("--model") + 1], "deepseek")
        self.assertIn("--dir", args)
        self.assertEqual(args[args.index("--dir") + 1], "/")
        self.assertEqual(args[-1], "test prompt")

    def test_hermes_args_builder(self):
        opts = self.options(model="claude", files=True)
        args = MODULE["hermes_args"]("hermes", "test prompt", opts)
        self.assertEqual(args[0], "hermes")
        self.assertEqual(args[1], "chat")
        self.assertIn("-q", args)
        self.assertIn("-Q", args)
        self.assertIn("--safe-mode", args)
        self.assertIn("-m", args)
        self.assertEqual(args[args.index("-m") + 1], "claude")
        self.assertIn("--in", args)

    def test_clean_answer_filters_blue_dots(self):
        clean = MODULE["clean_answer"]
        raw = "🔵 **Researching files in order to locate test**\nls -la\n# shell comment"
        with patch("sys.stderr") as fake_stderr:
            res = clean(raw)
            self.assertEqual(res, "ls -la\n# shell comment")
            fake_stderr.write.assert_not_called()

    def test_agy_integration_command_and_actual_metadata(self):
        command = 'grep -rn --include="*.js" "getInLine" .'
        events = [
            {"event": "step_update", "step_update": {"step_type": "agent_response", "state": "DONE",
                "usage": {"input_tokens": 8000}}},
            {"event": "step_update", "step_update": {"step_type": "agent_response", "state": "DONE",
                "usage": {"input_tokens": 9000}}},
            {"event": "result", "result": {"status": "SUCCESS", "structured_output": {"command": command},
                "usage": {"input_tokens": 17000, "output_tokens": 123}}}]
        with tempfile.TemporaryDirectory() as directory:
            fake = Path(directory) / "agy"
            fake.write_text("#!/usr/bin/env python3\nimport pathlib,sys\n"
                "prompt=sys.argv[sys.argv.index('--print')+1]\n"
                "assert 'exactly ONE single-line Bash command' in prompt\n"
                "assert 'getInLine' in prompt\n"
                "assert sys.argv[sys.argv.index('--model')+1]=='requested-model'\n"
                "assert '--json-schema' in sys.argv\n"
                "pathlib.Path(sys.argv[sys.argv.index('--log-file')+1]).write_text(\n"
                "'Propagating selected model override to backend: label=\"Actual Model\"\\n'\n"
                "'URL: https://example.invalid/models/actual-model:streamGenerateContent?alt=sse')\n"
                f"print({chr(10).join(json.dumps(e) for e in events)!r})\n")
            fake.chmod(0o700)
            env = dict(os.environ, PATH=directory + os.pathsep + os.environ["PATH"])
            for quiet in (False, True):
                args = [sys.executable, str(SCRIPT), "--response", "command", "--backend", "agy", "--model", "requested-model"]
                if quiet:
                    args.append("--quiet")
                args.append("getInLine in all js files")
                result = subprocess.run(args, env=env, capture_output=True, text=True, timeout=5)
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertEqual(result.stdout, command + "\n")
                if quiet:
                    self.assertEqual(result.stderr, "")
                else:
                    self.assertIn("model=Actual Model [actual-model] (runtime)", result.stderr)
                    self.assertIn("input tokens=17,000", result.stderr)
                    self.assertIn("context tokens (last request)=9,000", result.stderr)
                    self.assertIn("context limit=not reported", result.stderr)

    def test_agy_parser_rejects_partial_failed_and_prose_results(self):
        parse = MODULE["agy_result"]
        for event in ({"event": "step_update", "step_update": {"text_delta": "ls"}},
                      {"event": "result", "result": {"status": "ERROR", "response": "ls"}},
                      {"event": "result", "result": {"status": "SUCCESS", "response": "Use `ls` to list files"}},
                      {"event": "result", "result": {"status": "SUCCESS", "structured_output": {"command": 1}}}):
            with self.subTest(event=event), self.assertRaises(ValueError):
                parse(json.dumps(event))

    def test_agy_json_response_fallback_without_usage(self):
        event = {"event": "result", "result": {"status": "SUCCESS", "response": '{"command":"ls -la"}'}}
        self.assertEqual(MODULE["agy_result"](json.dumps(event)), ("ls -la", {}, None))

    def test_agy_uses_configured_model_when_not_overridden(self):
        with patch.dict(MODULE["agy_args"].__globals__, configured_agy_model=lambda: "Configured Model"):
            args = MODULE["agy_args"]("agy", "prompt", self.options())
            self.assertEqual(args[args.index("--model") + 1], "Configured Model")

    def test_agy_invalid_multiline_command_never_reaches_stdout(self):
        event = {"event": "result", "result": {"status": "SUCCESS",
            "structured_output": {"command": "ls\npwd"}}}
        with tempfile.TemporaryDirectory() as directory:
            fake = Path(directory) / "agy"
            fake.write_text("#!/usr/bin/env python3\n" + f"print({json.dumps(event)!r})\n")
            fake.chmod(0o700)
            env = dict(os.environ, PATH=directory + os.pathsep + os.environ["PATH"])
            result = subprocess.run([sys.executable, str(SCRIPT), "--response", "command", "--backend", "agy", "list files"],
                                    env=env, capture_output=True, text=True, timeout=5)
            self.assertEqual(result.returncode, 1)
            self.assertEqual(result.stdout, "")
            self.assertIn("single-line Bash command", result.stderr)

    def test_askai_sh_script_wrapper(self):
        wrapper = SCRIPT.with_name("askai.sh")
        self.assertTrue(wrapper.exists())
        self.assertTrue(os.access(wrapper, os.X_OK))
        res = subprocess.run([str(wrapper), "--help"], capture_output=True, text=True, timeout=5)
        self.assertEqual(res.returncode, 0)
        self.assertIn("--backend", res.stdout)


class ConfigurationTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.root = Path(self.temp.name)
        self.config = self.root / "config.json"
        self.config.write_text('{}')
        self.env = dict(os.environ, ASKAI_CONFIG=str(self.config),
                        PATH=str(self.root) + os.pathsep + os.environ["PATH"])
        for key in ("ASKAI_BACKEND", "ASKAI_MODEL", "ASKAI_RESPONSE"):
            self.env.pop(key, None)

    def tearDown(self):
        self.temp.cleanup()

    def run_cli(self, *args):
        return subprocess.run([sys.executable, str(SCRIPT), *args], env=self.env,
                              capture_output=True, text=True, timeout=5)

    def fake_codex(self, answer="pwd", fail=False):
        binary = self.root / "codex"
        binary.write_text("#!/usr/bin/env python3\nimport pathlib,sys,json\n"
                          "prompt=sys.stdin.read()\n"
                          f"pathlib.Path({str(self.root / 'codex-args')!r}).write_text(json.dumps(sys.argv))\n"
                          + ("print('unavailable', file=sys.stderr)\nsys.exit(9)\n" if fail else
                             "pathlib.Path(sys.argv[sys.argv.index('--output-last-message')+1])"
                             f".write_text({answer!r})\n"))
        binary.chmod(0o700)

    def fake_agy(self, answer="pwd", field="answer"):
        binary = self.root / "agy"
        event = {"event": "result", "result": {"status": "SUCCESS", "structured_output": {field: answer}}}
        binary.write_text("#!/usr/bin/env python3\nimport pathlib,sys,json\n"
                          f"pathlib.Path({str(self.root / 'agy-args')!r}).write_text(json.dumps(sys.argv))\n"
                          f"print({json.dumps(event)!r})\n")
        binary.chmod(0o700)

    def write_config(self, **values):
        self.config.write_text(json.dumps(values))

    def test_effective_defaults_and_precedence(self):
        result = self.run_cli("--show-config")
        self.assertEqual(result.returncode, 0, result.stderr)
        settings = json.loads(result.stdout)
        self.assertEqual(settings["backend"], "agy")
        self.assertEqual(settings["response"], "concise")
        self.assertEqual(settings["fallbacks"], [])
        self.write_config(backend="agy", model="file-model", response="concise", web=False,
                          file_access="all", fallbacks=["hermes"])
        self.env.update(ASKAI_BACKEND="opencode", ASKAI_MODEL="env-model", ASKAI_RESPONSE="one-line")
        result = self.run_cli("--agent", "codex", "--model", "cli-model", "--response", "command",
                              "--web", "--no-files", "--fallback", "agy:fallback-model", "--show-config")
        settings = json.loads(result.stdout)
        self.assertEqual(settings["backend"], "codex")
        self.assertEqual(settings["model"], "cli-model")
        self.assertEqual(settings["response"], "command")
        self.assertEqual(settings["file_access"], "none")
        self.assertTrue(settings["web"])
        self.assertEqual(settings["fallbacks"], [{"backend": "agy", "model": "fallback-model"}])
        result = self.run_cli("--no-fallbacks", "--show-config")
        self.assertEqual(json.loads(result.stdout)["fallbacks"], [])

    def test_config_path_discovery_and_explicit_override(self):
        load = MODULE["load_settings"]
        with patch.dict(os.environ, {"ASKAI_CONFIG": str(self.config)}):
            self.assertEqual(load()[1], str(self.config))
            explicit = self.root / "explicit.json"
            explicit.write_text('{"backend":"agy"}')
            self.assertEqual(load(str(explicit))[0]["backend"], "agy")
        xdg = self.root / "xdg"
        (xdg / "askai").mkdir(parents=True)
        (xdg / "askai/config.json").write_text('{"response":"one-line"}')
        with patch.dict(os.environ, {"XDG_CONFIG_HOME": str(xdg)}):
            with patch.dict(os.environ) as environment:
                environment.pop("ASKAI_CONFIG", None)
                self.assertEqual(load()[0]["response"], "one-line")
        with patch.dict(os.environ, {"XDG_CONFIG_HOME": str(self.root / "absent")}) as environment:
            environment.pop("ASKAI_CONFIG", None)
            self.assertEqual(Path(load()[1]).name, "askai.config.json")

    def test_bad_config_fails_before_any_backend_runs(self):
        self.fake_codex()
        for value in ([], {"backend": "unknown"}, {"timeout": True}, {"web": "false"},
                      {"model": ""}, {"models": {"wrong": "x"}}, {"max_sentences": 6},
                      {"fallbacks": [{"backend": "auto"}]}, {"fallbaks": []}):
            self.config.write_text(json.dumps(value))
            result = self.run_cli("test")
            self.assertEqual(result.returncode, 2, result.stderr)
            self.assertEqual(result.stdout, "")
        self.assertFalse((self.root / "codex-args").exists())
        result = self.run_cli("--config", str(self.root / "missing"), "test")
        self.assertEqual(result.returncode, 2)
        self.config.write_text('{broken')
        self.assertEqual(self.run_cli("test").returncode, 2)

    def test_primary_failure_uses_fallback_model_and_schema(self):
        self.fake_codex(fail=True)
        self.fake_agy("A concise answer.")
        self.write_config(backend="codex", model="primary-model", models={"agy": "fallback-model"}, fallbacks=["agy"])
        result = self.run_cli("--quiet", "explain this")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stdout, "A concise answer.\n")
        self.assertIn("codex failed", result.stderr)
        args = json.loads((self.root / "agy-args").read_text())
        self.assertEqual(args[args.index("--model") + 1], "fallback-model")
        self.assertNotIn("primary-model", args)
        self.assertEqual(json.loads(args[args.index("--json-schema") + 1])["required"], ["answer"])

    def test_invalid_primary_output_retries_same_backend_with_another_model(self):
        binary = self.root / "codex"
        binary.write_text("#!/usr/bin/env python3\nimport pathlib,sys\nsys.stdin.read()\n"
                          "model=sys.argv[sys.argv.index('--model')+1]\n"
                          "pathlib.Path(sys.argv[sys.argv.index('--output-last-message')+1])"
                          ".write_text('```bad```' if model=='first' else 'pwd')\n")
        binary.chmod(0o700)
        self.write_config(backend="codex", model="first", fallbacks=[{"backend": "codex", "model": "second"}])
        result = self.run_cli("test")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stdout, "pwd\n")
        self.assertIn("failed", result.stderr)

    def test_missing_binary_falls_back_and_no_fallback_flag_stops_retry(self):
        self.fake_agy()
        self.write_config(backend="codex", fallbacks=[{"backend": "agy", "model": "chosen"}])
        self.env["PATH"] = str(self.root) + os.pathsep + "/usr/bin:/bin"
        result = self.run_cli("test")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("codex CLI is missing", result.stderr)
        result = self.run_cli("--no-fallbacks", "test")
        self.assertEqual(result.returncode, 127)
        self.assertEqual(result.stdout, "")

    def test_auto_command_and_prose_modes(self):
        for mode, answer in (("auto", "ls -la"), ("auto", "This is a complete answer. It has two sentences."),
                             ("one-line", "A short answer."), ("concise", "One fact.\nAnother fact.")):
            self.fake_codex(answer)
            result = self.run_cli("--backend", "codex", "--response", mode, "--quiet", "test")
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(result.stdout, answer + "\n")
            args = json.loads((self.root / "codex-args").read_text())
            instruction = next(arg for arg in args if arg.startswith("developer_instructions="))
            self.assertIn("Never execute commands", instruction)
        for mode, answer in (("one-line", "first\nsecond"),
                             ("auto", "One. Two. Three. Four. Five. Six."),
                             ("concise", "One. Two. Three. Four. Five. Six.")):
            self.fake_codex(answer)
            result = self.run_cli("--backend", "codex", "--response", mode, "test")
            self.assertEqual(result.returncode, 1, result.stderr)
            self.assertEqual(result.stdout, "")
        self.fake_codex("First. Second.")
        result = self.run_cli("--backend", "codex", "--max-sentences", "1", "test")
        self.assertEqual(result.returncode, 1)

    def test_fallback_chain_shares_one_timeout(self):
        binary = self.root / "codex"
        binary.write_text("#!/usr/bin/env python3\nimport time\ntime.sleep(30)\n")
        binary.chmod(0o700)
        self.fake_agy()
        self.write_config(backend="codex", fallbacks=["agy"])
        result = self.run_cli("--timeout", "1", "test")
        self.assertEqual(result.returncode, 124, result.stderr)
        self.assertEqual(result.stdout, "")
        self.assertFalse((self.root / "agy-args").exists())

    def test_primary_success_never_starts_fallback(self):
        self.fake_codex()
        self.fake_agy()
        self.write_config(backend="codex", fallbacks=["agy"])
        result = self.run_cli("test")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stdout, "pwd\n")
        self.assertFalse((self.root / "agy-args").exists())

    def test_ordered_failures_reach_opencode_with_explicit_fallback_model(self):
        self.fake_codex(fail=True)
        self.fake_agy("```invalid answer```", field="answer")
        binary = self.root / "opencode"
        event = {"type": "text", "part": {"text": "A useful answer."}}
        binary.write_text("#!/usr/bin/env python3\nimport sys\n"
                          "assert sys.argv[sys.argv.index('--model')+1]=='provider/backup'\n"
                          f"print({json.dumps(event)!r})\n")
        binary.chmod(0o700)
        self.write_config(backend="codex", fallbacks=["agy", {"backend": "opencode", "model": "provider/backup"}])
        result = self.run_cli("test")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stdout, "A useful answer.\n")
        self.assertLess(result.stderr.index("codex failed"), result.stderr.index("agy failed"))

    def test_hermes_accepts_concise_response(self):
        binary = self.root / "hermes"
        binary.write_text("#!/usr/bin/env python3\nimport sys\n"
                          "assert sys.argv[sys.argv.index('-m')+1]=='selected'\n"
                          "print('A concise answer.')\n")
        binary.chmod(0o700)
        result = self.run_cli("--backend", "hermes", "--model", "selected", "--response", "concise", "test")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stdout, "A concise answer.\n")


if __name__ == "__main__":
    unittest.main()
