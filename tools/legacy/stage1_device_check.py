"""Exercise stdin and real CPAL callbacks at volume zero. No listening claims."""
import argparse
import json
from pathlib import Path
import queue
import re
import subprocess
import threading
import time

parser = argparse.ArgumentParser()
parser.add_argument("source")
parser.add_argument("--binary", default="target/release/pslsvt-snd.exe")
args = parser.parse_args()
process = subprocess.Popen([str(Path(args.binary).resolve()), "--play", args.source, "--rate", "48000", "--volume", "0"],
                           stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, encoding="utf-8")
lines = queue.Queue()
log = []


def read_output():
    for line in process.stdout:
        lines.put(line.rstrip())
    lines.put(None)


reader = threading.Thread(target=read_output, daemon=True)
reader.start()


def send(text):
    process.stdin.write(text + "\n")
    process.stdin.flush()


def status(commands=""):
    send(commands + "\nstatus")
    deadline = time.monotonic() + 10
    while time.monotonic() < deadline:
        line = lines.get(timeout=max(0.01, deadline - time.monotonic()))
        if line is None:
            raise RuntimeError("player exited before replying")
        log.append(line)
        if line.startswith("Ошибка") or "panicked" in line:
            raise RuntimeError(line)
        match = re.match(r"Позиция: ([0-9.]+) / ([0-9.]+) с", line)
        if match:
            result = {"position": float(match[1]), "total": float(match[2])}
            result.update({name: int(value) for name, value in re.findall(r"(\w+): (\d+)", line.split("Diagnostics", 1)[1])})
            return result
    raise TimeoutError("status timeout")


try:
    initial = status("wait 1200")
    assert initial["read"] > 0 and initial["written"] > initial["read"]
    paused = status("pause\nwait 100")
    paused_later = status("wait 200")
    assert paused["read"] == paused_later["read"]
    assert paused["position"] == paused_later["position"]
    started = time.perf_counter()
    sought = status("seek 6\nwait 1")
    while sought["position"] != 6 or sought["read"] < sought["discard_until"]:
        assert time.perf_counter() - started < 1.0
        sought = status("wait 1")
    seek_ack_ms = (time.perf_counter() - started) * 1000
    assert sought["discarded"] > 0
    resumed = status("resume\nwait 300")
    assert 6.1 < resumed["position"] < 6.6
    rapid = status("seek 2\nseek 8\nwait 200")
    assert 8 <= rapid["position"] < 8.5
    stopped = status("stop\nwait 100")
    assert stopped["position"] == 0 and stopped["read"] >= stopped["discard_until"]
    restarted = status("play 1\nwait 250")
    assert 0 < restarted["position"] < 0.6
    send("quit")
    process.wait(timeout=5)
    assert process.returncode == 0
    summary = {"source": Path(args.source).name, "initial": initial, "paused": paused_later,
               "seek_software_ack_ms": seek_ack_ms, "sought": sought, "resumed": resumed,
               "rapid_seek": rapid, "stopped": stopped, "restarted": restarted, "exit_code": process.returncode,
               "note": "Volume zero: callback/position/marker checks, not a listening or loopback recording test."}
    print(json.dumps(summary, indent=2))
    report = Path("reports/local-stage1-device-" + Path(args.source).name + ".json")
    report.write_text(json.dumps(summary, indent=2), encoding="utf-8")
finally:
    if process.poll() is None:
        send("quit")
        process.wait(timeout=5)
    Path("reports/local-stage1-device-log.txt").write_text("\n".join(log) + "\n", encoding="utf-8")
