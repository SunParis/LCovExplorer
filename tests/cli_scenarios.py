"""Run deterministic CLI acceptance cases against a local model endpoint."""

import collections
import http.server
import json
import os
from pathlib import Path
import pty
import subprocess
import sys
import tempfile
import threading


class Scenario:
    """Answer the same model protocol used by the configured endpoint."""

    def __init__(self, root, mode):
        self.root = root
        self.source = root / "src"
        self.mode = mode
        self.calls = collections.Counter()
        self.barrier = threading.Barrier(2, timeout=8)
        self.lock = threading.Lock()

    def respond(self, data):
        stage = data["stage"]
        with self.lock:
            self.calls[stage] += 1
            attempt = self.calls[stage]
        if stage in ("collection", "discovery") and attempt == 1:
            self.barrier.wait()
        path = str(self.source / "editor/settings.py")
        native = str(self.source / "native/settings.c")
        if stage == "discovery":

            def location(file):
                return {
                    "path": file,
                    "evidence": [{"path": file, "start": 1, "end": 1}],
                }

            candidates = [
                {
                    "meaning": "Editor settings",
                    "locations": [location(path), location(native)],
                }
            ]
            if self.mode == "ambiguous":
                candidates.append(
                    {
                        "meaning": "Import settings",
                        "locations": [location(str(self.source / "other/settings.py"))],
                    }
                )
            return {"project": "An editor", "candidates": candidates}
        if stage == "collection":
            if self.mode == "unsupported":
                return {"unsupported": ["missing coverage mapping"], "plan": None}
            tasks = []
            for task_id, file, fmt in [
                ("native", "native.info", "lcov"),
                ("python", "settings.json", "coverage-py-json"),
            ]:
                report = str(self.root / "data" / file)
                if self.mode == "failed" or (
                    self.mode in ("partial", "repair-exhausted") and task_id == "native"
                ):
                    report += ".missing"
                tasks.append(
                    {
                        "id": task_id,
                        "reason": "Read saved measurements",
                        "inputs": [report],
                        "steps": [],
                        "report": {"path": report, "format": fmt},
                    }
                )
            if "failed_task" in data:
                tasks = [
                    task for task in tasks if task["id"] == data["failed_task"]["id"]
                ]
            return {"version": 1, "tasks": tasks}
        if stage == "filter":
            assert set(data["candidates"]).issubset({path, native})
            return {
                "decisions": [
                    {
                        "path": item,
                        "keep": self.mode != "empty",
                        "reason": "Target scope",
                    }
                    for item in data["candidates"]
                ]
            }
        assert stage == "report"
        assert data["path"] == path and data["uncovered"] == [7, 9]
        fixture = Path("docs/design/examples/explanation.json").read_text()
        reply = json.loads(fixture.replace("/work/editor/settings.py", path))
        if self.mode == "bad-report" or (self.mode == "repair" and attempt == 1):
            reply["groups"][0]["lines"] = [6]
        return reply


def command_for(binary, port, root, seed, use_config, max_retries):
    url = f"http://127.0.0.1:{port}"
    if use_config:
        config = root / "src/run.toml"
        seed_line = "" if seed is None else f"seed = {seed}\n"
        retry_line = "" if max_retries is None else f"max-retries = {max_retries}\n"
        config.write_text(
            'source = "."\ncoverage = "../data"\ntarget = "editor settings"\n'
            f'{seed_line}[llm]\nurl = "{url}"\nmodel-name = "fixture"\n'
            'api-key = "fixture-credential"\neffort = "medium"\n'
            f'{retry_line}'
            '[toolchain.tools]\nfirst = "/usr/bin/true"\nsecond = "/usr/bin/true"\n'
            '[toolchain.build]\ndirectory = "../data"\nbinaries = ["a", "b"]\n'
            '[[toolchain.source_map]]\nfrom = "/ci/native"\nto = "native"\n'
            '[[toolchain.source_map]]\nfrom = "/ci/editor"\nto = "editor"\n'
        )
        return [binary, "analyze", "--config", "src/run.toml"]
    command = [
        binary, "analyze",
        "--source", "src",
        "--coverage", "data",
        "--target", "editor settings",
        "--model-url", url,
        "--model-name", "fixture",
        "--api-key", "fixture-credential",
        "--effort", "medium",
        "--tool", "first=/usr/bin/true",
        "--tool", "second=/usr/bin/true",
        "--build-directory", "data",
        "--binary", "src/a",
        "--binary", "src/b",
        "--source-map", "/ci/native=src/native",
        "--source-map", "/ci/editor=src/editor",
    ]
    if seed is not None:
        command.extend(["--seed", str(seed)])
    if max_retries is not None:
        command.extend(["--max-retries", str(max_retries)])
    return command


def invoke(binary, root, mode, interactive=False, seed=None, use_config=False, max_retries=None):
    scenario = Scenario(root, mode)

    class Handler(http.server.BaseHTTPRequestHandler):
        def do_POST(self):
            incoming = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
            assert incoming["reasoning_effort"] == "medium"
            assert incoming["model"] == "fixture"
            assert self.headers["Authorization"] == "Bearer fixture-credential"
            message = incoming["messages"][-1]["content"]
            assert "fixture-credential" not in message
            if use_config:
                assert "run.toml" not in message
            data = json.loads(message)
            if data["stage"] == "collection":
                assert set(data["tools"]) == {"first", "second"}
                assert Path(data["build"]).resolve() == root / "data"
                assert [Path(p).resolve() for p in data["binaries"]] == [
                    root / "src/a", root / "src/b"
                ]
            answer = json.dumps(scenario.respond(data))
            stage = data["stage"]
            if (
                (mode == "worker-failure" and stage == "collection")
                or (mode == "repair-exhausted" and "failed_task" in data)
                or (mode == "mixed" and stage == "report" and scenario.calls[stage] == 1)
            ):
                self.send_response(503)
                self.send_header("Retry-After", "0")
                self.end_headers()
                return
            if mode == "mixed" and stage == "report" and scenario.calls[stage] == 2:
                answer = "{"
            if mode == "malformed" and data["stage"] == "report":
                if scenario.calls["report"] == 1:
                    answer += " trailing prose"
                else:
                    assert "trailing characters" in data["correction"]["error"]
                    assert "trailing prose" in data["correction"]["previous_excerpt"]
            payload = json.dumps(
                {"choices": [{"message": {"content": answer}}]}
            ).encode()
            self.send_response(200)
            self.send_header("Content-Length", str(len(payload)))
            self.end_headers()
            self.wfile.write(payload)

        def log_message(self, *args):
            pass

    with http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler) as server:
        thread = threading.Thread(
            target=server.serve_forever, kwargs={"poll_interval": 0.01}
        )
        thread.start()
        try:
            command = command_for(binary, server.server_port, root, seed, use_config, max_retries)
            if interactive:
                master, slave = pty.openpty()
                try:
                    os.write(master, b"1\n")
                    result = subprocess.run(
                        command, stdin=slave, cwd=root, capture_output=True, text=True, timeout=25
                    )
                finally:
                    os.close(master)
                    os.close(slave)
            else:
                result = subprocess.run(
                    command,
                    cwd=root,
                    stdin=subprocess.DEVNULL,
                    capture_output=True,
                    text=True,
                    timeout=25,
                    env={**os.environ, "TMPDIR": str(root)},
                )
        finally:
            server.shutdown()
            thread.join()
            if use_config:
                (root / "src/run.toml").unlink()
    return result, scenario.calls


def main(binary):
    with tempfile.TemporaryDirectory() as temporary:
        root = Path(temporary)
        for name in ("src/editor", "src/native", "src/other", "data"):
            (root / name).mkdir(parents=True)
        (root / "src/editor/settings.py").write_text(
            Path("docs/design/examples/settings.py").read_text()
        )
        native = root / "src/native/settings.c"
        native.write_text("int scale(void) { return 1; }\n")
        (root / "src/other/settings.py").write_text("def unrelated(): return 1\n")
        (root / "data/native.info").write_text("SF:/ci/native/settings.c\nDA:1,1\nend_of_record\n")
        (root / "data/settings.json").write_text(
            json.dumps(
                {
                    "files": {
                        "/ci/editor/settings.py": {
                            "executed_lines": [4, 5, 6, 8, 10, 13, 14],
                            "missing_lines": [7, 9],
                            "excluded_lines": [],
                        }
                    }
                }
            )
        )
        baseline, calls = invoke(binary, root, "ok")
        assert baseline.returncode == 0, baseline.stderr
        assert calls == {"report": 1, "collection": 1, "discovery": 1, "filter": 1}
        assert (
            "Collected native" in baseline.stdout
            and "Collected python" in baseline.stdout
        )
        assert "Seed `42`" in baseline.stdout
        assert baseline.stdout == invoke(binary, root, "ok", seed=42)[0].stdout
        assert "Seed `0`" in invoke(binary, root, "ok", seed=0)[0].stdout
        for use_config in (False, True):
            unsupported, calls = invoke(
                binary, root, "unsupported", use_config=use_config, max_retries=0
            )
            assert unsupported.returncode == 1 and calls["collection"] == 1
            assert "missing coverage mapping" in unsupported.stderr
            for mode, limit, stage in [
                ("worker-failure", None, "collection"),
                ("worker-failure", 0, "collection"),
                ("mixed", 1, "report"),
            ]:
                failed, calls = invoke(
                    binary, root, mode, use_config=use_config, max_retries=limit
                )
                expected = 10 if limit is None else limit
                assert failed.returncode == 1, failed.stderr
                assert calls[stage] == expected + 1
                assert "panicked" not in failed.stderr and stage in failed.stderr
                assert f"retry limit {expected} exhausted" in failed.stderr
                assert not failed.stdout and "fixture-credential" not in failed.stderr
                assert set(root.iterdir()) == {root / "src", root / "data"}
            recovered, calls = invoke(
                binary, root, "mixed", use_config=use_config, max_retries=2
            )
            assert recovered.returncode == 0, recovered.stderr
            assert recovered.stdout == baseline.stdout and calls["report"] == 3
            partial, calls = invoke(
                binary, root, "repair-exhausted", use_config=use_config, max_retries=1
            )
            assert partial.returncode == 0, partial.stderr
            assert calls["collection"] == 3 and calls["report"] == 1
            assert "Partial collection" in partial.stdout and "Collected python" in partial.stdout
            assert "retry limit 1 exhausted" in partial.stdout
            assert "panicked" not in partial.stderr
        for seed in (None, 0):
            direct, _ = invoke(binary, root, "ok", seed=seed)
            configured, _ = invoke(binary, root, "ok", seed=seed, use_config=True)
            assert configured.returncode == direct.returncode == 0, configured.stderr
            assert configured.stdout == direct.stdout
        for mode, code, needle in [
            ("partial", 0, "Partial collection"),
            ("failed", 1, "collection"),
            ("ambiguous", 3, "Import settings"),
            ("empty", 4, "Filtering removed"),
            ("repair", 0, "settings.resolve_theme"),
            ("malformed", 0, "settings.resolve_theme"),
            ("bad-report", 1, "missing [7]"),
        ]:
            result, calls = invoke(binary, root, mode)
            assert result.returncode == code, (mode, result.stderr, result.stdout)
            assert needle in (result.stderr if code == 1 else result.stdout)
            if mode in ("repair", "malformed", "bad-report"):
                assert calls["filter"] == 1 and calls["report"] == 2
        result, calls = invoke(binary, root, "ambiguous", interactive=True)
        assert result.returncode == 0 and calls["collection"] == 1, result.stderr
        assert "Select a component" in result.stderr
        print(
            "Verified concurrent start, repeatability, partial results, all exit outcomes, and terminal clarification."
        )


if __name__ == "__main__":
    main(sys.argv[1])
