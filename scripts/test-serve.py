#!/usr/bin/env python3
"""Exercise the browser server of the packaged FastKraken with invented settings folders and free ports."""

import argparse
import base64
import errno
import fcntl
import hashlib
import hmac
import json
import os
import queue
import re
import signal
import socket
import struct
import subprocess
import sys
import tempfile
import threading
import time
import urllib.error
import urllib.request
from concurrent.futures import ThreadPoolExecutor
from contextlib import suppress
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
PATIENCE = 30
FLAGS = ("--serve", "--from-app")
PARENT = "import subprocess, sys; subprocess.Popen(sys.argv[2:], stdin=subprocess.PIPE if sys.argv[1] == 'own' else None).wait()"
WINDOW_STATE = {
    "window": {"display": None, "x": 80.0, "y": 40.0, "width": 1300.0, "height": 820.0, "mode": "windowed"},
    "columns": {"sidebar": 250.0, "panel": 400.0},
}


def until(what, look):
    end = time.monotonic() + PATIENCE
    while time.monotonic() < end:
        if found := look():
            return found
        time.sleep(0.02)
    raise RuntimeError(f"Waited {PATIENCE} s for {what}")


def free_ports(count):
    held = [socket.create_server(("127.0.0.1", 0)) for _ in range(count)]
    try:
        return [place.getsockname()[1] for place in held]
    finally:
        for place in held:
            place.close()


def listening(group):
    found = subprocess.run(["/usr/sbin/lsof", "-nP", "-a", "-g", str(group), "-iTCP", "-sTCP:LISTEN", "-Fpn"],
                           capture_output=True, text=True, check=False).stdout.splitlines()
    return [int(line[1:]) for line in found if line[0] == "p"], [line[1:] for line in found if line[0] == "n"]


def refuses(port):
    with socket.socket() as probe:
        return probe.connect_ex(("127.0.0.1", port)) == errno.ECONNREFUSED


def alive(pid):
    try:
        os.kill(pid, 0)
    except ProcessLookupError:
        return False
    return True


class Serving:
    def __init__(self, app, base, port, *flags, parent=(), stdin=subprocess.PIPE, state=None, **variables):
        self.app, self.base, self.port = app, base, port
        self.state = base / "state"
        if not self.state.exists():
            self.state.mkdir(parents=True)
            self.write("settings.json", {"login_path": False, "reopen_last": False})
            self.write("state.json", state or {})
        env = {key: value for key, value in os.environ.items()
               if not key.startswith(("GIT_", "FASTKRAKEN_")) and key != "SSH_AUTH_SOCK"}
        env.update(HOME=str(base), FASTKRAKEN_STATE_DIR=str(self.state), FASTKRAKEN_REMOTE_PORT=str(port),
                   GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM="1", **variables)
        self.process = subprocess.Popen([*parent, app / "Contents/MacOS/fastkraken", *(flags or FLAGS)],
                                        stdin=stdin, stdout=subprocess.PIPE, stderr=subprocess.PIPE, env=env,
                                        start_new_session=True)
        self.group = self.process.pid
        self.lines, self.errors = queue.Queue(), []
        self.readers = [threading.Thread(target=self.read_lines), threading.Thread(target=self.read_errors)]
        for reader in self.readers:
            reader.start()

    def __enter__(self):
        return self

    def __exit__(self, *failure):
        if failure[0]:
            with suppress(ProcessLookupError, PermissionError):
                os.killpg(self.group, signal.SIGKILL)
        self.process.wait(PATIENCE)

    def read_lines(self):
        for line in self.process.stdout:
            self.lines.put(line.decode())
        self.lines.put(None)

    def read_errors(self):
        for line in self.process.stderr:
            self.errors.append(line.decode())

    def next(self):
        try:
            line = self.lines.get(timeout=PATIENCE)
        except queue.Empty:
            raise RuntimeError(f"No line within {PATIENCE} s") from None
        return line and json.loads(line)

    def expect(self, name, /, **rest):
        line = self.next()
        if line is None:
            self.readers[1].join(PATIENCE)
        assert line and line["type"] == name, (name, line, self.errors)
        assert rest.items() <= line.items(), (rest, line)
        return line

    def ready(self):
        self.url = self.expect("ready")["url"]
        found = re.fullmatch(rf"http://127\.0\.0\.1:{self.port}/\?token=([0-9a-f]{{64}})", self.url)
        assert found, "The address has another form"
        self.token = found[1]
        return self

    def finish(self, *kinds):
        for kind in kinds:
            self.expect(kind)
        assert self.next() is None, "There are more lines than expected"
        code = self.process.wait(PATIENCE)
        for reader in self.readers:
            reader.join(PATIENCE)
        return code

    def stop(self, *kinds):
        self.process.stdin.close()
        code = self.finish(*kinds)
        assert code == 0, (code, self.errors)
        self.keep_the_secret()

    def keep_the_secret(self):
        assert not any(self.token in line for line in self.errors), "The token is in the error output"
        for path in self.base.rglob("*"):
            assert not path.is_file() or self.token.encode() not in path.read_bytes(), f"The token is in {path.name}"

    def write(self, name, change):
        path = self.state / name
        with (self.state / "state.lock").open("a") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX)
            value = json.loads(path.read_text()) if path.exists() else {}
            fresh = path.with_suffix(".fresh")
            fresh.write_text(json.dumps(value | change))
            fresh.replace(path)

    def saved(self, name):
        return json.loads((self.state / name).read_text())


def fetch(port, path, method="GET", **headers):
    request = urllib.request.Request(f"http://127.0.0.1:{port}{path}", method=method, headers=headers)
    try:
        with urllib.request.urlopen(request, timeout=PATIENCE) as answer:
            return answer.status, answer.headers["Content-Type"], answer.read()
    except urllib.error.HTTPError as answer:
        return answer.code, answer.headers["Content-Type"], answer.read()


def proof(token, *words):
    return hmac.new(token.encode(), " ".join(words).encode(), hashlib.sha256).hexdigest()


class Page:
    def __init__(self, port, token):
        self.origin, self.seq, self.heard = f"http://127.0.0.1:{port}", 0, {}
        number = os.urandom(32).hex()
        challenge = json.loads(fetch(port, f"/challenge?page={number}", "POST", Origin=self.origin)[2])
        nonce = challenge["nonce"]
        self.knows_the_token = challenge["proof"] == proof(token, "host", number, nonce)
        self.link = socket.create_connection(("127.0.0.1", port), PATIENCE)
        self.stream = self.link.makefile("rb")
        key = base64.b64encode(os.urandom(16)).decode()
        self.link.sendall((f"GET /ws?nonce={nonce}&proof={proof(token, 'page', '/ws', nonce)} HTTP/1.1\r\n"
                           f"Host: 127.0.0.1:{port}\r\nOrigin: {self.origin}\r\nUpgrade: websocket\r\n"
                           f"Connection: Upgrade\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: {key}\r\n\r\n").encode())
        self.status = int(self.stream.readline().split()[1])
        while self.stream.readline().strip():
            pass

    def close(self):
        self.stream.close()
        self.link.close()

    def write(self, kind, body):
        mask = os.urandom(4)
        size = bytes([0x80 | len(body)]) if len(body) < 126 else b"\xfe" + struct.pack(">H", len(body))
        covered = bytes(byte ^ mask[at % 4] for at, byte in enumerate(body))
        self.link.sendall(bytes([0x80 | kind]) + size + mask + covered)

    def tell(self, kind, **rest):
        self.write(1, json.dumps({"type": kind, **rest}).encode())

    def act(self, kind, **rest):
        self.seq += 1
        self.tell(kind, seq=self.seq, **rest)
        return self.seq

    def press(self, key, command=False):
        mods = {"control": False, "alt": False, "shift": False, "platform": command}
        pressed = self.act("key_down", key=key, key_char=None, held=False, mods=mods)
        self.act("key_up", key=key, mods=mods)
        return pressed

    def hello(self):
        self.tell("hello", width=1280, height=800, scale=1, mac=True, touch=False)
        self.wait("a picture", lambda message: isinstance(message, int))

    def receive(self):
        kind, size = self.stream.read(2)
        if size >= 126:
            size, = struct.unpack(">H" if size == 126 else ">Q", self.stream.read(2 if size == 126 else 8))
        body = self.stream.read(size)
        assert kind & 0x80, "The server splits its messages"
        if kind & 15 == 1:
            message = json.loads(body)
            self.heard[message["type"]] = message
            return message
        if kind & 15 == 2 and body[0] in (3, 4):
            number, seq = struct.unpack_from("<II", body, 4)
            self.tell("ack", frame=number)
            return seq
        if kind & 15 == 9:
            self.write(10, body)
        return None

    def wait(self, what, wanted):
        end = time.monotonic() + PATIENCE
        while time.monotonic() < end:
            message = self.receive()
            if message is not None and wanted(message):
                return message
        raise RuntimeError(f"Waited {PATIENCE} s for {what}")

    def said(self, kind, **rest):
        def fits(_=None):
            return kind in self.heard and rest.items() <= self.heard[kind].items()
        return fits() or self.wait(kind, fits)

    def drawn(self, seq):
        self.wait("a picture after the input", lambda message: isinstance(message, int) and message >= seq)


def connected(serving):
    page = Page(serving.port, serving.token)
    assert page.knows_the_token and page.status == 101, page.status
    page.hello()
    serving.expect("connected")
    return page


def page_loads_and_only_this_mac_can_reach_it(app, base, port):
    folder = app / "Contents/Resources/Browser"
    with Serving(app, base, port) as serving:
        serving.ready()
        found = listening(serving.group)
        assert found == ([serving.process.pid], [f"127.0.0.1:{port}"]), found
        kinds = {".html": "text/html", ".js": "text/javascript", ".css": "text/css", ".wasm": "application/wasm"}
        files = [path for path in folder.rglob("*") if path.is_file()]
        assert {"index.html", "main.js", "fk_remote_client.js", "fk_remote_client_bg.wasm"} <= {path.name for path in files}
        for path in files:
            status, kind, body = fetch(port, f"/{path.relative_to(folder)}")
            assert status == 200 and kind.startswith(kinds[path.suffix]) and body == path.read_bytes(), path.name
        assert fetch(port, "/")[2] == (folder / "index.html").read_bytes()
        assert fetch(port, "/../Info.plist")[0] == 404
        assert fetch(port, "/", Host="example.com")[0] == 403
        stranger = Page(port, "0" * 64)
        assert not stranger.knows_the_token and stranger.status == 401, stranger.status
        stranger.close()
        silent = Page(port, serving.token)
        silent.said("hello")
        silent.close()
        connected(serving).close()
        serving.expect("disconnected")
        serving.stop("stopping")


def closing_the_pipe_says_goodbye_to_the_page(app, base, port):
    with Serving(app, base, port) as serving:
        page = connected(serving.ready())
        serving.process.stdin.close()
        page.said("bye")
        code = serving.finish("stopping")
        assert code == 0, (code, serving.errors)
        page.close()


def a_taken_port_and_a_missing_page_are_named(app, base, port):
    with Serving(app, base / "first", port) as first:
        first.ready()
        with Serving(app, base / "second", port) as second:
            assert second.expect("failed", kind="port_taken")["text"]
            assert second.finish() != 0
        assert fetch(port, "/")[0] == 200
        first.stop("stopping")
    (base / "empty").mkdir()
    with Serving(app, base / "third", port, FASTKRAKEN_REMOTE_CLIENT=str(base / "empty")) as third:
        assert third.expect("failed", kind="page_missing")["text"]
        assert third.finish() != 0


def nothing_stays_when_the_parent_is_killed(app, base, port, holder):
    with Serving(app, base, port, parent=(sys.executable, "-c", PARENT, holder)) as serving:
        serving.ready()
        (pid,), places = listening(serving.group)
        assert pid != serving.process.pid and places == [f"127.0.0.1:{port}"], places
        serving.process.kill()
        serving.finish("stopping")
        until("the end of the server", lambda: not alive(pid))
        assert refuses(port), "Something still answers at the port"


def the_terminal_way_ignores_the_end_of_its_input(app, base, port):
    client = str(app / "Contents/Resources/Browser")
    with Serving(app, base, port, "--serve", stdin=subprocess.DEVNULL, FASTKRAKEN_REMOTE_CLIENT=client) as serving:
        until("the address", lambda: serving.errors or serving.process.poll() is not None)
        found = re.fullmatch(rf"http://127\.0\.0\.1:{port}/\?token=([0-9a-f]{{64}})\n", serving.errors[0])
        assert found, "The first line is not the address"
        page = Page(port, found[1])
        page.hello()
        assert serving.process.poll() is None and fetch(port, "/")[0] == 200
        serving.process.terminate()
        page.said("bye")
        page.close()
        code = serving.finish()
        assert code == 0, (code, serving.errors)


def git(app, folder, *args):
    command = [app / "Contents/Helpers/git/bin/git", "-C", folder, "-c", "user.name=Probe", "-c", "user.email=nobody@example.invalid"]
    env = {"HOME": str(folder.parent), "GIT_CONFIG_GLOBAL": os.devnull, "GIT_CONFIG_NOSYSTEM": "1"}
    return subprocess.run([*command, *args], env=env, check=True, capture_output=True, text=True).stdout.strip()


def repository(app, folder):
    folder.mkdir(parents=True)
    git(app, folder, "init", "-qb", "main", "--template=")
    git(app, folder, "commit", "-qm", "First step", "--allow-empty")
    return folder


def opening(folder):
    place = list(os.fsencode(folder))
    return {"session": [place], "last_repository": place}


def undo_space(settings):
    place = 0xCBF29CE484222325
    for byte in os.fsencode(settings):
        place = (place ^ byte) * 0x100000001B3 % 2**64
    return f"browser/{place:016x}/main"


def two_servers_keep_out_of_each_other_s_way(app, base, port):
    trail = repository(app, base / "trail")
    tip = git(app, trail, "rev-parse", "HEAD")
    first_space, second_space = (undo_space(base / name / "state") for name in ("first", "second"))
    entry = {"id": 0, "title": "Delete branch lake", "at": 5, "head": None, "was": None,
             "changes": [{"delete-ref": {"reference": "refs/heads/lake", "oid": tip, "upstream": None}}]}
    journals = {first_space: {"undo": [entry], "redo": [], "next": 1}}
    kept, *stale = (f"refs/fastkraken/undo/{name}" for name in (f"{first_space}/0/0", f"{first_space}/9/0", f"{second_space}/9/0"))
    for name in (kept, *stale):
        git(app, trail, "update-ref", name, tip)
    def refs():
        return git(app, trail, "for-each-ref", "--format=%(refname)", "refs/fastkraken").split()
    known = {**opening(trail), "repositories": [{"directory": list(os.fsencode(trail / ".git")), "journals": journals}]}
    other_port, = free_ports(1)
    with Serving(app, base / "first", port, state=known) as first:
        first.ready()
        until("the first server's tidying", lambda: refs() == [kept, stale[1]] or refs() == [stale[1], kept])
        with Serving(app, base / "second", other_port, state=opening(trail)) as second:
            second.ready()
            until("the second server's tidying", lambda: stale[1] not in refs())
            assert refs() == [kept], refs()
            second.stop("stopping")
        with Serving(app, base / "first", other_port) as twin:
            assert "same settings" in twin.expect("failed", kind="other")["text"]
            assert twin.finish() != 0
        first.stop("stopping")
    with Serving(app, base / "first", other_port) as successor:
        successor.ready().stop("stopping")
    assert refs() == [kept], refs()


def both_sides_keep_their_settings(app, base, port):
    before = {**WINDOW_STATE, **opening(repository(app, base / "trail"))}
    window = {"default_branch": "trunk", "zoom": 110}
    with Serving(app, base, port, state=before) as serving:
        page = connected(serving.ready())
        page.said("title", text="trail — main")
        serving.write("settings.json", window)
        page.drawn(page.press("j", command=True))
        page.press("p", command=True)
        page.said("text_input", active=True)
        page.drawn(page.act("text", text="Use increased contrast"))
        page.press("enter")
        until("the browser's change", lambda: serving.saved("settings.json").get("contrast") == "increased")
        page.close()
        serving.expect("disconnected")
        serving.stop("stopping")
        settings, memory = serving.saved("settings.json"), serving.saved("state.json")
        assert window.items() <= settings.items() and settings["contrast"] == "increased", settings
        assert not settings.get("sidebar_hidden"), "The browser hid the window's sidebar"
        assert before.items() <= memory.items(), memory


CHECKS = {
    "page": page_loads_and_only_this_mac_can_reach_it,
    "goodbye": closing_the_pipe_says_goodbye_to_the_page,
    "failures": a_taken_port_and_a_missing_page_are_named,
    "killed parent": lambda *place: nothing_stays_when_the_parent_is_killed(*place, "own"),
    "killed parent, pipe held elsewhere": lambda *place: nothing_stays_when_the_parent_is_killed(*place, "shared"),
    "terminal": the_terminal_way_ignores_the_end_of_its_input,
    "settings": both_sides_keep_their_settings,
    "two servers": two_servers_keep_out_of_each_other_s_way,
}


def run(app, chosen):
    failed = []
    with tempfile.TemporaryDirectory(prefix="fk-serve-", dir="/tmp") as folder, ThreadPoolExecutor() as workers:
        base = Path(folder).resolve()
        ports = free_ports(len(chosen))
        running = {
            name: workers.submit(CHECKS[name], app, base / str(place), port)
            for place, (name, port) in enumerate(zip(chosen, ports, strict=True))
        }
        for name, check in running.items():
            problem = check.exception()
            print(f"{name}: {'passed' if problem is None else f'failed: {type(problem).__name__} {problem}'}", flush=True)
            if problem is not None:
                failed.append(name)
    if failed:
        raise SystemExit(f"Failed: {', '.join(failed)}")
    print(f"Passed all {len(chosen)} checks of the browser server.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("app", nargs="?", type=Path, default=ROOT / "dist/FastKraken.app")
    parser.add_argument("--only", action="append", choices=CHECKS, help="Run this check, not all")
    given = parser.parse_args()
    run(given.app.resolve(), given.only or list(CHECKS))
