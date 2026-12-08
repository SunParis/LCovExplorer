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
            tasks = []
            for task_id, file, fmt in [
                ("native", "native.info", "lcov"),
                ("python", "settings.json", "coverage-py-json"),
            ]:
                report = str(self.root / "data" / file)
                if self.mode == "failed" or (
                    self.mode == "partial" and task_id == "native"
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


def invoke(binary, root, mode, interactive=False):
    scenario = Scenario(root, mode)

    class Handler(http.server.BaseHTTPRequestHandler):
        def do_POST(self):
            incoming = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
            data = json.loads(incoming["messages"][-1]["content"])
            answer = json.dumps(scenario.respond(data))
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
            config = root / "model.toml"
            config.write_text(
                f"[llm]\nurl='http://127.0.0.1:{server.server_port}'\n"
                "api-key='example'\nmodel-name='fixture'\n"
            )
            command = [
                binary,
                "analyze",
                "--source",
                root / "src",
                "--coverage",
                root / "data",
                "--model",
                config,
                "--toolchain",
                root / "tools.toml",
                "--target",
                "editor settings",
                "--seed",
                "42",
            ]
            if interactive:
                master, slave = pty.openpty()
                try:
                    os.write(master, b"1\n")
                    result = subprocess.run(
                        command, stdin=slave, capture_output=True, text=True, timeout=25
                    )
                finally:
                    os.close(master)
                    os.close(slave)
            else:
                result = subprocess.run(
                    command,
                    stdin=subprocess.DEVNULL,
                    capture_output=True,
                    text=True,
                    timeout=25,
                )
        finally:
            server.shutdown()
            thread.join()
    return result, scenario.calls


def main(binary):
    with tempfile.TemporaryDirectory() as temporary:
        root = Path(temporary)
        for name in ("src/editor", "src/native", "src/other", "data"):
            (root / name).mkdir(parents=True)
        (root / "tools.toml").write_text("[tools]\n")
        (root / "src/editor/settings.py").write_text(
            Path("docs/design/examples/settings.py").read_text()
        )
        native = root / "src/native/settings.c"
        native.write_text("int scale(void) { return 1; }\n")
        (root / "src/other/settings.py").write_text("def unrelated(): return 1\n")
        (root / "data/native.info").write_text(f"SF:{native}\nDA:1,1\nend_of_record\n")
        (root / "data/settings.json").write_text(
            json.dumps(
                {
                    "files": {
                        "editor/settings.py": {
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
        assert baseline.stdout == invoke(binary, root, "ok")[0].stdout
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
