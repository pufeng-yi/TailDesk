"""仅构建专用客户端和单元测试，所有子进程均隐藏运行。"""
from pathlib import Path
import hashlib
import json
import os
import subprocess
import sys

root = Path(__file__).resolve().parents[1]
out = root / "evidence"
out.mkdir(exist_ok=True)
environment = dict(os.environ, CI="true", CARGO_TERM_COLOR="never")


def hidden(args, *, stderr, timeout=None):
    return subprocess.run(
        args, cwd=root / "src-tauri", env=environment, stdin=subprocess.DEVNULL,
        stdout=subprocess.PIPE, stderr=stderr, timeout=timeout,
        creationflags=subprocess.CREATE_NO_WINDOW,
    )


def build(label, target, args):
    run = hidden(["cargo", *args, "--message-format=json"], stderr=subprocess.PIPE)
    (out / f"{label}.jsonl").write_bytes(run.stdout)
    (out / f"{label}.log").write_bytes(run.stderr)
    executable = None
    for line in run.stdout.decode("utf-8").splitlines():
        try:
            item = json.loads(line)
        except json.JSONDecodeError:
            continue
        if item.get("reason") == "compiler-message" and run.returncode:
            print(item["message"]["rendered"])
        if (item.get("reason") == "compiler-artifact"
                and item["target"]["name"] == target and item.get("executable")):
            executable = Path(item["executable"]).resolve(strict=True)
    if run.returncode:
        print(run.stderr.decode("utf-8", errors="replace"))
        raise SystemExit(run.returncode)
    if not executable:
        raise SystemExit(f"Missing Cargo artifact for {target}")
    return executable


fixture = build("rust-fixture-build", "fixture-client",
                ["build", "--release", "--locked", "--bin", "fixture-client"])
environment["TAILPROBE_TEST_FIXTURE"] = str(fixture)
environment["TAILPROBE_TEST_SHA256"] = hashlib.sha256(fixture.read_bytes()).hexdigest()
executable = build("rust-test-build", "tailprobe_tauri",
                   ["test", "--lib", "--release", "--locked", "--no-run"])
timer_test = "tests::default_scheduler_runs_two_thirty_second_intervals"
timer = "--timer" in sys.argv
args = ([timer_test, "--ignored", "--exact"] if timer else
        ["--test-threads=4", "--include-ignored", "--skip", timer_test])
result = hidden([executable, *args, "--nocapture"], stderr=subprocess.STDOUT, timeout=130)
name = "rust-timer" if timer else "rust-regression"
(out / f"{name}.log").write_bytes(result.stdout)
print(result.stdout.decode("utf-8", errors="replace"))
print(f"{name}: exit {result.returncode}")
raise SystemExit(result.returncode)
