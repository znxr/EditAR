#!/usr/bin/env python3
import ctypes
import json
import os
import shutil
import subprocess
import sys
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

MAC = sys.platform == "darwin"
WINDOWS = sys.platform == "win32"
ROOT = Path(__file__).resolve().parent.parent
EDITAR = ROOT / "target/debug" / ("editar.exe" if WINDOWS else "editar")
SHOTS = ROOT / "dist/shots"
BASE = Path.home() / "try-editar"
WORK = BASE / "work"
OUT = WORK / "out"
MAC_KEYS = {"F1": 122, "F4": 118, "F5": 96, "F9": 101, "F10": 109, "F12": 111, "Enter": 36, "Escape": 53, "Down": 125, "Home": 115, "Tab": 48}
WINDOWS_KEYS = {"Enter": "{ENTER}", "Escape": "{ESC}", "Down": "{DOWN}", "Home": "{HOME}", "Tab": "{TAB}"}
failures = []
app = None


def script(text):
    if MAC:
        lines = ['tell application "System Events"', *text.split("\n"), "end tell"]
        subprocess.run(["osascript", *(part for line in lines for part in ("-e", line))], check=True)
    else:
        load = "Add-Type -AssemblyName System.Windows.Forms, System.Drawing;"
        subprocess.run(["powershell", "-NoProfile", "-Command", load + text], check=True)


def press(key, control=False, shift=False, wait=0.6):
    if MAC:
        held = [name for name, on in (("command down", control), ("shift down", shift)) if on]
        using = " using {" + ", ".join(held) + "}" if held else ""
        code = MAC_KEYS.get(key)
        script((f"key code {code}" if code else f'keystroke "{key}"') + using)
    else:
        name = WINDOWS_KEYS.get(key, "{" + key + "}")
        name = ("^" if control else "") + ("+" if shift else "") + name
        script(f"[System.Windows.Forms.SendKeys]::SendWait('{name}')")
    time.sleep(wait)


def write(text):
    if MAC:
        script(f'keystroke "{text}"')
    else:
        script(f"[System.Windows.Forms.SendKeys]::SendWait('{text}')")
    time.sleep(0.8)


def shot(name):
    path = SHOTS / f"{name}.png"
    if MAC:
        subprocess.run(["screencapture", "-x", str(path)], check=True)
    else:
        script(
            "$b = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds;"
            "$i = New-Object System.Drawing.Bitmap $b.Width, $b.Height;"
            "[System.Drawing.Graphics]::FromImage($i).CopyFromScreen($b.Location, [System.Drawing.Point]::Empty, $b.Size);"
            f"$i.Save('{path}')"
        )


def chord(key, first=";"):
    if MAC:
        script(f'keystroke "{first}" using {{command down}}\ndelay 0.2\nkeystroke "{key}"')
    else:
        script(f"[System.Windows.Forms.SendKeys]::SendWait('^{first}{key}')")
    time.sleep(0.6)


def command(name):
    press("F1")
    write(name)
    press("Enter", wait=1.5)


def open_file(name, line=1):
    press("p", control=True)
    write(name)
    press("Enter", wait=1.5)
    press("p", control=True)
    write(f":{line}")
    press("Enter", wait=1)


def check(what, passed):
    print(("ok      " if passed else "FAILED  ") + what, flush=True)
    if not passed:
        failures.append(what)
        shot("failed-" + "".join(c if c.isalnum() else "-" for c in what))
    return passed


def made(name, seconds):
    limit = time.time() + seconds
    while time.time() < limit:
        if (OUT / name).exists():
            return True
        time.sleep(0.5)
    return False


def save(name, text):
    path = WORK / name
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text, encoding="utf-8", newline="\n")


def run(*command, cwd=None):
    program = shutil.which(command[0]) or command[0]
    return subprocess.run([program, *command[1:]], cwd=cwd or WORK, check=True)


def place():
    if MAC:
        asked = ["osascript", "-e", 'tell application "System Events" to get position of window 1 of process "editar"']
        return [int(part) for part in subprocess.run(asked, check=True, capture_output=True, text=True).stdout.split(",")]
    bounds = (ctypes.c_long * 4)()
    ctypes.windll.user32.GetWindowRect(ctypes.c_void_p(ctypes.windll.user32.GetForegroundWindow()), bounds)
    return list(bounds[:2])


def mouse(kind, x, y):
    if not MAC:
        ctypes.windll.user32.SetCursorPos(x, y)
        return ctypes.windll.user32.mouse_event({"down": 2, "up": 4}.get(kind, 1), 0, 0, 0, 0)

    class Point(ctypes.Structure):
        _fields_ = [("x", ctypes.c_double), ("y", ctypes.c_double)]

    screen = ctypes.CDLL("/System/Library/Frameworks/ApplicationServices.framework/ApplicationServices")
    screen.CGEventCreateMouseEvent.restype = ctypes.c_void_p
    screen.CGEventCreateMouseEvent.argtypes = [ctypes.c_void_p, ctypes.c_uint32, Point, ctypes.c_uint32]
    screen.CGEventPost.argtypes = [ctypes.c_uint32, ctypes.c_void_p]
    screen.CGEventPost(0, screen.CGEventCreateMouseEvent(None, {"move": 5, "down": 1, "drag": 6, "up": 2}[kind], Point(x, y), 0))


def drag_window(when, down=14, way=1):
    left, top = place()
    x, y = left + (160 if MAC else 110), top + down
    for kind, by in [("move", -4), ("move", 0), ("down", 0), *(("drag", 12 * step) for step in range(1, 11)), ("up", 120)]:
        mouse(kind, x + by * way, y + by * way)
        time.sleep(0.1)
    time.sleep(1)
    now = place()
    print(f"the window went from {left}, {top} to {now[0]}, {now[1]}", flush=True)
    check(f"the window moves by its title bar {when}", (now[0] - left) * way > 10 and (now[1] - top) * way > 10)


def start(folder, fresh=True, **more):
    global app
    for name in ("config", "state", "data", "cache"):
        os.environ[f"XDG_{name.upper()}_HOME"] = str(BASE / name)
    if fresh:
        shutil.rmtree(BASE / "data/editar/unsaved", ignore_errors=True)
    settings = {
        "glass": False,
        "restore_tabs": False,
        "proactive": "Off",
        "git_auto_fetch": 0,
        "agent_open": False,
        "updates": False,
        **more,
    }
    for name, value in (("config/editar/settings.json", settings), ("state/editar/state.json", {"trusted": [str(folder)]})):
        path = BASE / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(json.dumps(value))
    app = subprocess.Popen([str(EDITAR), "--foreground", str(folder)], cwd=folder, stderr=open(BASE / "errors.log", "w"))
    time.sleep(15)
    is_open("after opening a project")
    if MAC:
        script('set frontmost of process "editar" to true')
        time.sleep(1)


def is_open(when):
    if not check(f"EditAR is still open {when}", app.poll() is None):
        errors = (BASE / "errors.log").read_text(encoding="utf-8", errors="replace")
        (SHOTS / "errors.txt").write_text(errors, encoding="utf-8")
        print(f"it ended with {app.returncode}", errors[:1500], flush=True)
        sys.exit(1)


def stop():
    app.terminate()
    app.wait(20)


def prepare():
    shutil.rmtree(BASE, ignore_errors=True)
    OUT.mkdir(parents=True)
    SHOTS.mkdir(parents=True, exist_ok=True)
    mark = lambda name: json.dumps((OUT / name).as_posix())
    save(
        "python/step.py",
        f'open({mark("python-before")}, "w").close()\ntotal = 1 + 2\nopen({mark("python-after")}, "w").close()\nprint(total)\n',
    )
    save(
        "node/step.js",
        f'require("fs").writeFileSync({mark("node-before")}, "");\nconst total = 1 + 2;\nrequire("fs").writeFileSync({mark("node-after")}, "");\nconsole.log(total);\n',
    )
    save("go/go.mod", "module shop\n\ngo 1.21\n")
    save(
        "go/main.go",
        f'package main\n\nimport "os"\n\nfunc main() {{\n\tos.WriteFile({mark("go-before")}, nil, 0o644)\n\ttotal := add(1, 2)\n\tos.WriteFile({mark("go-after")}, nil, 0o644)\n\tprintln(total)\n}}\n\nfunc add(a, b int) int {{\n\treturn a + b\n}}\n',
    )
    save(
        "go/main_test.go",
        f'package main\n\nimport (\n\t"os"\n\t"testing"\n)\n\nfunc TestAdds(t *testing.T) {{\n\tos.WriteFile({mark("test-go")}, nil, 0o644)\n\tif add(1, 2) != 3 {{\n\t\tt.Fatal("wrong")\n\t}}\n}}\n\nfunc TestFails(t *testing.T) {{\n\tif got := add(1, 2); got != 4 {{\n\t\tt.Errorf("got %d, want 4", got)\n\t}}\n}}\n',
    )
    save("rust/Cargo.toml", '[package]\nname = "shop"\nversion = "0.1.0"\nedition = "2021"\n\n[workspace]\n')
    save(
        "rust/src/main.rs",
        f'fn main() {{\n    std::fs::write({mark("rust-before")}, "").unwrap();\n    let total = add(1, 2);\n    std::fs::write({mark("rust-after")}, "").unwrap();\n    println!("{{total}}");\n}}\n\nfn add(a: i32, b: i32) -> i32 {{\n    a + b\n}}\n\n#[test]\nfn adds() {{\n    std::fs::write({mark("test-cargo")}, "").unwrap();\n    assert_eq!(add(1, 2), 3);\n}}\n\n#[test]\nfn fails() {{\n    assert_eq!(add(1, 2), 4);\n}}\n',
    )
    save("descripción-larga-del-camión-del-señor-español.txt", "año\n")
    save("длинное-описание-проекта-на-русском-языке.txt", "привет\n")
    save("python/pytest.ini", "[pytest]\n")
    save("python/shop.py", "def add(a, b):\n    if a < 0:\n        return 0\n    return a + b\n")
    save(
        "python/test_shop.py",
        f'from shop import add\n\n\ndef test_adds():\n    open({mark("test-pytest")}, "w").close()\n    total = add(1, 2)\n    open({mark("test-pytest-after")}, "w").close()\n    assert total == 3\n\n\ndef test_fails():\n    assert add(1, 2) == 4\n',
    )
    body = 'fs.writeFileSync(%s, "");\n  expect(1 + 2).toBe(3);\n});\n\ntest("fails", () => {\n  expect(1 + 2).toBe(4);\n});\n'
    save("vitest/a.test.js", 'import fs from "node:fs";\nimport { expect, test } from "vitest";\n\ntest("adds", () => {\n  ' + body % mark("test-vitest"))
    save("jest/a.test.js", 'const fs = require("fs");\n\ntest("adds", () => {\n  ' + body % mark("test-jest"))
    save("playwright/a.spec.js", 'const fs = require("fs");\nconst { expect, test } = require("@playwright/test");\n\ntest("adds", () => {\n  ' + body % mark("test-playwright"))
    save(
        "node/a.test.js",
        f'const fs = require("fs");\nconst test = require("node:test");\nconst assert = require("node:assert");\n\ntest("adds", () => {{\n  fs.writeFileSync({mark("test-node")}, "");\n  assert.equal(1 + 2, 3);\n}});\n\ntest("fails", () => {{\n  assert.equal(1 + 2, 4);\n}});\n',
    )
    save("node/package.json", "{}\n")
    for folder, packages in (("vitest", ["vitest", "@vitest/coverage-v8"]), ("jest", ["jest"]), ("playwright", ["@playwright/test"])):
        save(f"{folder}/package.json", "{}\n")
        run("npm", "install", "--save-dev", "--no-audit", "--no-fund", *packages, cwd=WORK / folder)
    run(sys.executable, "-m", "venv", ".venv", cwd=WORK / "python")
    python = WORK / "python/.venv" / ("Scripts/python.exe" if WINDOWS else "bin/python")
    run(str(python), "-m", "pip", "install", "-q", "pytest", "pytest-cov")
    run("rustup", "component", "add", "rust-analyzer")
    run("cargo", "test", "--no-run", cwd=WORK / "rust")
    run("go", "vet", "./...", cwd=WORK / "go")
    save(".gitignore", "node_modules\n.venv\ntarget\nout\n")
    git = lambda *args: run("git", "-c", "user.name=t", "-c", "user.email=t@example.com", *args)
    git("init", "-qb", "main")
    for branch, text in ((None, "old"), ("topic", "theirs"), ("main", "ours")):
        if branch:
            git("checkout", "-q", *(["-b"] if branch == "topic" else []), branch)
        save("prices.txt", f"first\n{text}\nlast\n")
        git("add", "-A")
        git("commit", "-qm", text)
    try:
        git("merge", "topic")
    except subprocess.CalledProcessError:
        pass


def debug(name, file, line):
    open_file(file, line)
    is_open(f"after opening {file}")
    press("F9")
    press("F5", wait=4)
    shot(f"debug-{name}-1-start")
    if not (OUT / f"{name}-before").exists():
        press("Enter")
    is_open(f"after debugging {file}")
    if check(f"{name}: the program starts under the debugger", made(f"{name}-before", 150)):
        time.sleep(4)
        shot(f"debug-{name}-2-paused")
        if check(f"{name}: it stops at the breakpoint", not (OUT / f"{name}-after").exists()):
            press("F10", wait=2)
            shot(f"debug-{name}-3-step")
            press("F5")
            check(f"{name}: it continues", made(f"{name}-after", 20))
    press("F5", shift=True, wait=2)


def tests():
    chord("t")
    time.sleep(4)
    shot("tests-1-found")
    chord("a")
    for name in ("pytest", "node", "go", "cargo", "vitest", "jest", "playwright"):
        check(f"{name}: its tests run from the panel", made(f"test-{name}", 90))
    time.sleep(15)
    open_file("test_shop.py")
    shot("tests-2-results")
    chord("v")
    time.sleep(60)
    open_file("python/shop.py")
    shot("tests-3-coverage")
    for name in ("test-pytest", "test-pytest-after"):
        (OUT / name).unlink(missing_ok=True)
    open_file("test_shop.py", 6)
    press("F9")
    chord("d")
    if not made("test-pytest", 8):
        press("Enter")
    if check("a single test starts under the debugger", made("test-pytest", 60)):
        time.sleep(4)
        shot("tests-4-debug")
        check("a single test stops at the breakpoint", not (OUT / "test-pytest-after").exists())
    press("F5", shift=True, wait=2)


def conflicts():
    open_file("prices.txt", 3)
    shot("conflict-1-found")
    command("keep the incoming lines")
    press("s", control=True, wait=2)
    shot("conflict-2-kept")
    text = (WORK / "prices.txt").read_text(encoding="utf-8")
    check("a conflict keeps the chosen side", text.split() == ["first", "theirs", "last"])
    command("split editor right")
    shot("split")


def references():
    folder = WORK / "rust"
    start(folder)
    open_file("main.rs", "3:18")
    time.sleep(60)
    command("Peek definition")
    time.sleep(3)
    shot("references-0-peek")
    press("Escape")
    press("F12", shift=True, wait=5)
    shot("references-1-list")
    press("Enter", wait=2)
    for step, line, text, key in (("next", 8, "pub", "F4"), ("after", 15, "return;", None)):
        press("Home")
        write(f"{text} ")
        press("s", control=True, wait=2)
        shot(f"references-2-{step}")
        lines = (folder / "src/main.rs").read_text(encoding="utf-8").split("\n")
        check(f"references: it goes to the {step} use", text in lines[line - 1])
        if key:
            press(key, wait=2)
    is_open("after the references")
    stop()


def pulls():
    folder = BASE / "pulls"
    run("git", "clone", "-q", "https://github.com/octocat/Hello-World.git", str(folder), cwd=BASE)
    start(folder)
    command("git: pull requests")
    time.sleep(12)
    shot("pulls-1-list")
    press("Down")
    press("Enter", wait=10)
    shot("pulls-2-one")
    is_open("after the pull requests")
    stop()


def routes():
    folder = WORK / "routes"
    folder.mkdir()
    (folder / "app.js").write_text(
        "async function load(id) {\n  return db.query('SELECT * FROM carts WHERE id = $1', [id])\n}\n\napp.get('/carts/:id', (req, res) => load(req.params.id))\n",
        encoding="utf-8",
    )
    start(folder)
    command("follow a route")
    time.sleep(4)
    press("Enter", wait=3)
    shot("route-1-tables")
    press("Down")
    press("Down")
    press("Enter", wait=2)
    press("Home")
    write("await ")
    press("s", control=True, wait=2)
    lines = (folder / "app.js").read_text(encoding="utf-8").split("\n")
    check("a route leads to its query", "await" in lines[1])
    stop()


PROBE = """
import json, os, subprocess, sys, threading
OUT = os.environ["PROBE_OUT"]
CALLS = [
    ("rename_symbol", {"path": "src/price.rs", "line": 1, "column": 8, "new_name": "sum_all"}),
    ("code_navigation", {"kind": "callers", "path": "src/price.rs", "line": 1, "column": 8}),
    ("move_file", {"path": "src/price.rs", "to": "src/money.rs"}),
    ("run_tests", {"scope": "all"}),
    ("trace_route", {}),
]

def drive(server):
    env = {**os.environ, **{one["name"]: one["value"] for one in server["env"]}}
    pipe = subprocess.Popen([server["command"], *server["args"]], stdin=subprocess.PIPE, stdout=subprocess.PIPE, env=env, text=True, encoding="utf-8")
    answers = {}
    for ix, (name, arguments) in enumerate(CALLS):
        pipe.stdin.write(json.dumps({"jsonrpc": "2.0", "id": ix, "method": "tools/call", "params": {"name": name, "arguments": arguments}}) + "\\n")
        pipe.stdin.flush()
        answers[name] = json.loads(pipe.stdout.readline())
    with open(OUT + ".part", "w", encoding="utf-8") as file:
        json.dump(answers, file, indent=1)
    os.replace(OUT + ".part", OUT)

for line in sys.stdin:
    message = json.loads(line)
    if "id" not in message or "method" not in message:
        continue
    result = {}
    if message["method"] == "initialize":
        result = {"protocolVersion": 1, "agentCapabilities": {}}
    if message["method"] == "session/new":
        result = {"sessionId": "s"}
        own = next(one for one in message["params"]["mcpServers"] if one["name"] == "editar")
        threading.Timer(60, drive, [own]).start()
    print(json.dumps({"jsonrpc": "2.0", "id": message["id"], "result": result}), flush=True)
"""


def tools():
    folder = WORK / "tools"
    save("tools/Cargo.toml", '[package]\nname = "tools"\nversion = "0.1.0"\nedition = "2021"\n\n[workspace]\n')
    save("tools/src/price.rs", "pub fn total(a: i32, b: i32) -> i32 {\n    a + b\n}\n")
    save("tools/src/main.rs", "mod price;\n\nfn main() {\n    println!(\"{}\", price::total(1, 2));\n}\n\n#[test]\nfn adds() {\n    assert_eq!(price::total(1, 2), 3);\n}\n")
    save("probe.py", PROBE)
    os.environ["PROBE_OUT"] = str(OUT / "tools.json")
    start(folder, agent="Probe", agents={"Probe": [sys.executable, str(WORK / "probe.py")]}, agent_open=True)
    open_file("main.rs", 4)
    done = made("tools.json", 300)
    shot("tools-1-done")
    if check("tools: the agent gets its answers", done):
        text = (OUT / "tools.json").read_text(encoding="utf-8")
        (SHOTS / "tools.json").write_text(text, encoding="utf-8")
        answers = json.loads(text)
        main = (folder / "src/main.rs").read_text(encoding="utf-8")
        check("tools: a symbol is renamed everywhere", main.count("sum_all(1, 2)") == 2)
        check("tools: a file moves and its uses follow", (folder / "src/money.rs").exists() and "mod money;" in main)
        check("tools: the tests run", "1 passed, 0 failed" in answers["run_tests"]["result"]["content"][0]["text"])
    is_open("after the tools")
    stop()


CHATS = """
import json, os, sys, threading, time
OUT = os.environ["CHATS_OUT"]
turns = {"main": 0, "side": 0}
stopped = threading.Event()

def send(**message):
    print(json.dumps({"jsonrpc": "2.0", **message}), flush=True)

def update(session, kind, **more):
    send(method="session/update", params={"sessionId": session, "update": {"sessionUpdate": kind, **more}})

def answer(session, turn, text):
    turns[session] += 1
    if turns[session] > 1:
        update(session, "cursor_update", cursorId=f"before-{turns[session]}", anchor={"type": "agent_message", "messageId": "m", "position": "after"}, capabilities={"fork": {}})
    if "change it" in text:
        time.sleep(2)
        with open("price.txt", "a") as file:
            file.write("agent\\n")
    if "send help" in text:
        update(session, "subagent_update", sessionId="helper", title="Look around", description="Explore", capabilities={"cancel": {}}, state={"state": "running"})
        stopped.wait(120)
        update(session, "subagent_update", sessionId="helper", state={"state": "idle", "stopReason": "cancelled"})
    update(session, "agent_message_chunk", content={"type": "text", "text": f"Answer {turns[session]} of {session}."})
    send(id=turn, result={"stopReason": "end_turn"})

for line in sys.stdin:
    message = json.loads(line)
    method, params = message.get("method"), message.get("params") or {}
    if method in ("session/prompt", "session/fork", "session/cancel"):
        with open(OUT, "a", encoding="utf-8") as file:
            file.write(json.dumps([method, params["sessionId"], "".join(part.get("text", "") for part in params.get("prompt", []))]) + "\\n")
    if method == "session/cancel" and params["sessionId"] == "helper":
        stopped.set()
    if method == "session/prompt":
        threading.Thread(target=answer, args=(params["sessionId"], message["id"], params["prompt"][0]["text"])).start()
    elif method and "id" in message:
        results = {
            "initialize": {"protocolVersion": 1, "agentCapabilities": {"sessionCapabilities": {"fork": {}}}},
            "session/new": {"sessionId": "main"},
            "session/fork": {"sessionId": "side"},
        }
        send(id=message["id"], result=results.get(method, {}))
"""


def chats():
    folder = WORK / "chats"
    price = folder / "price.txt"
    save("chats/price.txt", "mine\n")
    save("chats.py", CHATS)
    git = lambda *args: run("git", "-c", "user.name=t", "-c", "user.email=t@example.com", *args, cwd=folder)
    git("init", "-qb", "main")
    git("add", "-A")
    git("commit", "-qm", "first")
    os.environ["CHATS_OUT"] = str(OUT / "chats")

    def asked():
        return [json.loads(line) for line in (OUT / "chats").read_text(encoding="utf-8").splitlines()] if (OUT / "chats").exists() else []

    def ask(text):
        write(text)
        press("Enter", wait=5)

    start(folder, agent="Chats", agents={"Chats": [sys.executable, str(WORK / "chats.py")]}, agent_open=True)
    command("Agent: New chat")
    time.sleep(4)
    ask("How is it added")
    command("Agent: Reply to a message")
    press("Enter", wait=1.5)
    shot("chats-1-reply")
    ask("And the tax")
    last = asked()[-1][2] if asked() else ""
    check("chats: a reply carries the message", "And the tax" in last and "Answer 1 of main" in last)
    ask("change it")
    check("chats: the agent changes a file", "agent" in price.read_text(encoding="utf-8"))
    command("Agent: Go back to a message")
    press("Enter", wait=2)
    shot("chats-2-back")
    press("Enter", wait=4)
    check("chats: going back returns the files", price.read_text(encoding="utf-8").split() == ["mine"])
    command("Agent: Undo going back")
    time.sleep(3)
    check("chats: going back can be undone", price.read_text(encoding="utf-8").split() == ["mine", "agent"])
    command("Agent: Ask in a side chat")
    time.sleep(4)
    ask("only here")
    shot("chats-3-side")
    check("chats: the side chat has its own conversation", any(one[0] == "session/fork" for one in asked()) and any(one[1] == "side" and "only here" in one[2] for one in asked()))
    command("Agent: Close the side chat")
    ask("send help")
    command("Agent: Look at a subagent")
    press("Enter", wait=2)
    shot("chats-4-subagent")
    command("Agent: Stop")
    time.sleep(2)
    check("chats: only the subagent stops", [one[1] for one in asked() if one[0] == "session/cancel"] == ["helper"])
    is_open("after the chats")
    stop()


def catalog():
    start(WORK)
    for name, program in (("goose", "goose"), ("dirac", "dirac")):
        command("agent catalog")
        time.sleep(8)
        press("a", control=True)
        write(name)
        shot(f"catalog-{name}-1-found")
        press("Enter", wait=3)
        shot(f"catalog-{name}-2-asks")
        press("Enter")
        receipt = BASE / f"data/editar/agents/acp-{program}/editar.json"
        limit = time.time() + 240
        while time.time() < limit and not receipt.exists():
            time.sleep(1)
        time.sleep(2)
        shot(f"catalog-{name}-3-installed")
        check(f"catalog: {name} is installed", receipt.exists())
    press("Enter", wait=1)
    command("toggle agent")
    time.sleep(20)
    shot("catalog-4-connected")
    is_open("after the catalog")
    stop()


class Jira(BaseHTTPRequestHandler):
    asked = []
    status = {"name": "To do", "statusCategory": {"key": "new"}}

    def log_message(self, *_):
        pass

    def answer(self):
        body = self.rfile.read(int(self.headers.get("Content-Length") or 0)).decode()
        path = self.path.split("?")[0]
        self.asked.append(f"{self.command} {path} {body}")
        ana, leo = ({"accountId": f"u{ix}", "displayName": name} for ix, name in ((1, "Ana Ruiz"), (2, "Leo Park")))
        fields = {"status": self.status, "updated": "2026-12-22T10:00:00.000+0000", "project": {"name": "Shop"}, "assignee": ana, "issuetype": {"name": "Task"}, "priority": {"name": "High"}}
        ticket = lambda key, title, sprint: {"id": key, "key": key, "fields": {**fields, "summary": title, "customfield_7": sprint}}
        if path.endswith("/transitions") and self.command == "POST":
            Jira.status = {"name": "In progress", "statusCategory": {"key": "indeterminate"}}
        answers = {
            "field": [{"id": "customfield_7", "schema": {"custom": "com.pyxis.greenhopper.jira:gh-sprint"}}],
            "jql": {"issues": [ticket("SHOP-1", "Apply the discount before taxes", [{"name": "Sprint 14", "state": "active"}]), ticket("SHOP-2", "Pay with a saved card", None)]},
            "myself": ana,
            "search": [ana, leo] if "assignable" in path else {"values": [{"key": "SHOP", "name": "Shop"}]},
            "issuetypes": {"issueTypes": [{"id": "1", "name": "Task"}]},
            "issue": {"id": "3", "key": "SHOP-3"},
            "bulk": {"values": [leo]},
            "SHOP-3": {**ticket("SHOP-3", "Try it", None), "transitions": [{"id": "21", "to": {"name": "In progress", "statusCategory": {"key": "indeterminate"}}}]},
        }
        data = json.dumps(answers.get(path.rsplit("/", 1)[-1])).encode()
        self.send_response(200)
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    do_GET = do_POST = do_PUT = answer


def tickets():
    folder = BASE / "shop"
    folder.mkdir()
    (folder / "cart.py").write_text("total = 1\n", encoding="utf-8")
    git = lambda *args: run("git", "-c", "user.name=t", "-c", "user.email=t@example.com", *args, cwd=folder)
    git("init", "-qb", "main")
    git("add", "-A")
    git("commit", "-qm", "start")
    server = ThreadingHTTPServer(("127.0.0.1", 8765), Jira)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    seen = lambda *parts: any(all(part in one for part in parts) for one in Jira.asked)
    start(folder)
    command("tickets: github")
    press("Tab")
    press("Enter", wait=1)
    for text in ("http://127.0.0.1:8765", "ana@example.com", "secret"):
        write(text)
        press("Enter" if text == "secret" else "Tab")
    time.sleep(8)
    shot("tickets-1-list")
    lists = sum("search/jql" in one for one in Jira.asked)
    check("tickets: the key is kept in the keychain and read back", lists > 1)
    command("tickets: new")
    time.sleep(3)
    write("Try it")
    press("Tab")
    write("Hi @leo")
    time.sleep(3)
    shot("tickets-2-mention")
    press("Enter")
    press("Enter", control=True, wait=6)
    shot("tickets-3-created")
    check("tickets: one is created with its mention", seen("POST /rest/api/2/issue ", "Try it", "[~accountid:u2]"))
    check("tickets: the new one is assigned", seen("/SHOP-3/assignee", "u1"))
    press("Tab")
    press("Enter", wait=3)
    shot("tickets-4-start")
    for _ in range(4):
        press("Tab")
    press("Enter", wait=6)
    shot("tickets-5-started")
    branch = subprocess.run(["git", "branch", "--show-current"], cwd=folder, capture_output=True, text=True).stdout
    check("tickets: starting creates the branch", branch.startswith("SHOP-3"))
    check("tickets: starting moves the ticket", seen("POST /rest/api/2/issue/SHOP-3/transitions", "21"))
    command("file icons")
    time.sleep(12)
    shot("icons")
    is_open("after the tickets and the icons")
    stop()
    server.shutdown()


def remote():
    server = Path("C:/Windows/System32/OpenSSH/sshd.exe" if WINDOWS else "/usr/sbin/sshd")
    if not os.environ.get("CI"):
        print("skipped remote folders: they change the ssh settings of this user", flush=True)
        return
    if not check("remote: there is an ssh server to try with", server.exists()):
        return
    keys, folder = BASE / "ssh", BASE / "far"
    keys.mkdir()
    folder.mkdir()
    (folder / "notes.txt").write_text("first\n", encoding="utf-8", newline="\n")
    there = folder.as_posix()
    for name in ("host", "me"):
        run("ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-f", str(keys / name))
    daemon = None
    if WINDOWS:
        there = f"/{there[0].lower()}{there[2:]}"
        allowed = "C:\\ProgramData\\ssh\\administrators_authorized_keys"
        script(
            "$ErrorActionPreference = 'Stop'; Set-Service sshd -StartupType Manual; Start-Service sshd;"
            f"Copy-Item '{keys / 'me.pub'}' '{allowed}';"
            f"icacls '{allowed}' /inheritance:r /grant 'Administrators:F' /grant 'SYSTEM:F';"
            "New-Item 'HKLM:\\SOFTWARE\\OpenSSH' -Force | Out-Null;"
            "New-ItemProperty 'HKLM:\\SOFTWARE\\OpenSSH' -Name DefaultShell -Value 'C:\\Program Files\\Git\\bin\\bash.exe' -Force | Out-Null;"
            "Restart-Service sshd"
        )
    else:
        (keys / "sshd.conf").write_text(
            f"Port 2222\nListenAddress 127.0.0.1\nHostKey {keys / 'host'}\nAuthorizedKeysFile {keys / 'me.pub'}\nPidFile none\nStrictModes no\nUsePAM no\n",
            encoding="utf-8",
        )
        daemon = subprocess.Popen([str(server), "-D", "-e", "-f", str(keys / "sshd.conf")], stderr=open(SHOTS / "sshd.txt", "w"))
    own = Path.home() / ".ssh"
    own.mkdir(**({} if WINDOWS else {"mode": 0o700}), exist_ok=True)
    with open(own / "config", "a", encoding="utf-8") as config:
        config.write(f"\nHost far\n  HostName 127.0.0.1\n  Port {22 if WINDOWS else 2222}\n  IdentityFile {(keys / 'me').as_posix()}\n  StrictHostKeyChecking accept-new\n")
    time.sleep(3)
    tried = subprocess.run(["ssh", "-o", "BatchMode=yes", "far", "exec sh -lc 'echo ready; pwd'"], capture_output=True, text=True, timeout=60)
    print("ssh answers:", shutil.which("ssh"), tried.stdout.split(), tried.stderr.strip()[:500], flush=True)
    start(WORK)
    command("open a folder over ssh")
    write("another computer")
    press("Enter", wait=1.5)
    write(f"far:{there}")
    press("Enter", wait=4)
    shot("remote-0-opening")
    time.sleep(11)
    shot("remote-1-open")
    press("Enter", wait=3)
    open_file("notes.txt")
    write("mine ")
    press("s", control=True, wait=8)
    shot("remote-2-saved")
    text = (folder / "notes.txt").read_text(encoding="utf-8")
    check("remote: a saved file reaches the other computer", text.startswith("mine "))
    is_open("after the remote folder")
    stop()
    if daemon:
        daemon.terminate()


def basics():
    folder = WORK / "basics"
    name = "play.sh" if MAC else "play.bat"
    done = OUT / "own-run"
    save(f"basics/{name}", f'#!/bin/sh\ntouch "{done}"\n' if MAC else f'@echo done> "{done}"\r\n')
    (folder / name).chmod(0o755)
    save("basics/notes.md", "# Notes\n\nThe river.\n" + "\nA line.\n" * 60 + "\nThe last river.\n")
    save("basics/pairs.js", "pair(f(a, b), [1, 2])\n")
    save("basics/more.txt", "One more river\n")
    save("basics/options.jsonc", '// Options\n{\n    "size": 1,\n    // "old": 2,\n}\n')
    start(folder, custom_commands=[{"name": "Play", "kind": "terminal", "run": name, "button": "run"}])
    open_file("options.jsonc")
    shot("basics-1-form")
    open_file("notes.md")
    press("f", control=True)
    write("river")
    press("Enter")
    shot("basics-2-find")
    press("Escape")
    command("Run: Start")
    check("basics: Run starts the script of the user", made("own-run", 60))
    shot("basics-3-run")
    command("Search in files")
    write("river")
    time.sleep(2)
    command("Edit the search results together")
    write("lake")
    press("s", control=True, wait=2)
    shot("basics-4-results")
    texts = [(folder / name).read_text(encoding="utf-8") for name in ("notes.md", "more.txt")]
    check("basics: the results change together", [text.count("lake") for text in texts] == [2, 1])
    command("Search and replace by structure")
    press("a", control=True)
    write("pair{(}$1, $2{)}" if not MAC else "pair($1, $2)")
    press("Tab")
    write("two{(}$2, $1{)}" if not MAC else "two($2, $1)")
    time.sleep(2)
    press("Enter", wait=2)
    shot("basics-5-structure")
    press("s", control=True, wait=2)
    text = (folder / "pairs.js").read_text(encoding="utf-8")
    check("basics: the code changes by structure", text == "two([1, 2], f(a, b))\n")
    is_open("after the basics")
    stop()


def notes():
    folder = WORK / "keep"
    save("keep/plain.txt", "One line\n")
    start(folder)
    drag_window("in a project")
    drag_window("near its lower edge", 34, -1)
    shot("notes-1-moved")
    open_file("plain.txt")
    write("Mine ")
    press("n", control=True)
    write("A loose note")
    press("q", control=True, wait=4)
    if not check("notes: closing asks nothing", app.poll() is not None):
        stop()
    kept = [json.loads(path.read_text(encoding="utf-8"))["text"] for path in (BASE / "data/editar/unsaved").glob("*.json")]
    check("notes: both texts are kept", sorted(kept) == ["A loose note", "Mine One line\n"])
    start(folder, fresh=False)
    shot("notes-2-back")
    press("s", control=True, wait=2)
    shot("notes-3-save")
    press("Escape")
    is_open("after bringing the notes back")
    stop()


def repos():
    folder = WORK / "many"
    git = lambda name, *args: run("git", "-c", "user.name=t", "-c", "user.email=t@example.com", *args, cwd=folder / name)

    def make(name):
        save(f"many/{name}/{name}.txt", f"{name}\n")
        git(name, "init", "-qb", "main")
        git(name, "config", "user.name", "t")
        git(name, "config", "user.email", "t@example.com")
        git(name, "add", "-A")
        git(name, "commit", "-qm", "first")

    def last(name):
        return subprocess.run(["git", "log", "-1", "--format=%s"], cwd=folder / name, capture_output=True, text=True).stdout.strip()

    for name in ("api", "web", "docs"):
        make(name)
    save("many/api/api.txt", "changed\n")
    start(folder)
    for name in ("web", "late"):
        if name == "late":
            make(name)
            time.sleep(3)
        open_file(f"{name}.txt")
        write("More ")
        press("s", control=True, wait=2)
        command("Git: Source control")
        time.sleep(1)
        write(f"change {name}")
        shot(f"repos-{name}")
        press("Enter", control=True, wait=4)
        check(f"repositories inside a folder: {name} gets its commit", last(name) == f"change {name}")
    check("repositories inside a folder: the others are left alone", last("api") == last("docs") == "first")
    shot("repos-after")
    open_file("api.txt")
    command("Git: Stage everything")
    staged = subprocess.run(["git", "diff", "--cached", "--name-only"], cwd=folder / "api", capture_output=True, text=True).stdout.strip()
    check("only the keyboard: everything is staged", staged == "api.txt")
    command("Git: Commit")
    write("by keyboard")
    press("Enter", control=True, wait=4)
    check("only the keyboard: the commit is made", last("api") == "by keyboard")
    chord("r", "k")
    time.sleep(1)
    shot("repos-choose")
    write("web")
    press("Enter", wait=3)
    command("Git: Undo the last commit")
    time.sleep(2)
    check("only the keyboard: another repository is chosen", last("web") == "first" and last("api") == "by keyboard")
    press("e", control=True, shift=True)
    press("F10", shift=True, wait=1.5)
    shot("repos-menu")
    press("Escape")
    is_open("with many repositories")
    stop()


def hunt():
    folder = WORK / "hunt"
    git = lambda *args: run("git", "-c", "user.name=t", "-c", "user.email=t@example.com", *args, cwd=folder)
    save("hunt/check.js", f"""const fs = require("fs");
const text = fs.readFileSync("price.txt", "utf8");
fs.appendFileSync({json.dumps(str(OUT / "tries"))}, text);
process.exit(text.startsWith("good") ? 0 : 1);
""")
    git("init", "-qb", "main")
    for ix in range(1, 13):
        save("hunt/price.txt", f"{'good' if ix < 6 else 'bad'} {ix}\n")
        git("add", "-A")
        git("commit", "-qm", f"price {ix}")
    start(folder)
    command("When did it break?")
    press("a", control=True)
    write("node check.js")
    press("Enter", wait=12)
    shot("hunt")
    tries = (OUT / "tries").read_text(encoding="utf-8").split("\n") if (OUT / "tries").exists() else []
    check("the commit that broke it is found", {"good 5", "bad 6"} <= set(tries))
    is_open("after looking for a commit")
    open_file("price.txt")
    command("Film of this file")
    time.sleep(3)
    press("Home", wait=2)
    shot("film")
    is_open("after the film of a file")
    stop()


def main():
    prepare()
    start(WORK)
    shot("open")
    for name, file, line in (("python", "python/step.py", 2), ("node", "node/step.js", 2), ("go", "go/main.go", 7), ("rust", "rust/src/main.rs", 3)):
        debug(name, file, line)
    tests()
    conflicts()
    is_open("after everything else")
    stop()
    basics()
    notes()
    repos()
    hunt()
    references()
    routes()
    pulls()
    tickets()
    tools()
    chats()
    catalog()
    remote()
    print(f"{len(failures)} failed")
    sys.exit(bool(failures))


if __name__ == "__main__":
    main()
