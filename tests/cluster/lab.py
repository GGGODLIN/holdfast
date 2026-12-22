"""What the cluster tests share: real machines on a real virtax cluster, and a client that keeps one TCP connection.

Success is judged by what the client's own socket sees and by a packet capture, never by what Holdfast says.
Runs on the worker itself, as a user who may use sudo, with VIRTAX_API and VIRTAX_API_KEY set.
"""

import json
import os
import re
import subprocess
import tempfile
import threading
import time
import uuid

IMAGE = "mirror.gcr.io/library/python:3.14-alpine"  # Docker Hub allows too few pulls for a test run
PORT = 9000
TAPS = "virtax-x"  # Each machine has a device of this name: between two of them a packet is seen on nothing else.

SERVER = r"""
import json, socket, threading, time
def talk(conn):
    for line in conn.makefile():
        ask = json.loads(line)
        if ask.get("work"):
            time.sleep(ask["work"])
        conn.sendall((json.dumps({"id": ask["id"], "echo": ask["id"] * 2}) + "\n").encode())
listener = socket.create_server(("0.0.0.0", 9000), backlog=64)
while True:
    conn, _ = listener.accept()
    conn.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
    threading.Thread(target=talk, args=(conn,), daemon=True).start()
"""

CLIENT = r"""
import json, socket, struct, sys, threading, time
host, idle, interval, probes = sys.argv[1], *map(int, sys.argv[2:5])
sock = socket.create_connection((host, 9000), timeout=10)
sock.settimeout(None)
sock.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
if idle:
    sock.setsockopt(socket.SOL_SOCKET, socket.SO_KEEPALIVE, 1)
    sock.setsockopt(socket.IPPROTO_TCP, socket.TCP_KEEPIDLE, idle)
    sock.setsockopt(socket.IPPROTO_TCP, socket.TCP_KEEPINTVL, interval)
    sock.setsockopt(socket.IPPROTO_TCP, socket.TCP_KEEPCNT, probes)
said = threading.Lock()
def say(**what):
    with said:
        print(json.dumps(what), flush=True)
def hear():
    try:
        for line in sock.makefile():
            say(kind="reply", at=time.time(), **json.loads(line))
        say(kind="end", why="closed")
    except OSError as error:
        say(kind="end", why=error.strerror, errno=error.errno)
threading.Thread(target=hear, daemon=True).start()
say(kind="open", port=sock.getsockname()[1])
for line in sys.stdin:
    ask = json.loads(line)
    if ask.get("state"):
        say(kind="state", state=sock.getsockopt(socket.IPPROTO_TCP, socket.TCP_INFO, 8)[0])
        continue
    try:
        sock.sendall((json.dumps(ask) + "\n").encode())
        say(kind="sent", id=ask["id"], at=time.time())
    except OSError as error:
        say(kind="refused", id=ask["id"], why=error.strerror)
"""

ESTABLISHED = 1


def run(*words, check=True, timeout=150):
    done = subprocess.run(words, capture_output=True, text=True, timeout=timeout)
    if check and done.returncode:
        raise AssertionError(f"{' '.join(words)} failed: {done.stdout[-400:]}{done.stderr[-400:]}")
    return done


def vx(*words, check=True, timeout=90):
    done = run("vx", "--json", *words, check=check, timeout=timeout)
    text = done.stdout.strip()
    return json.loads(text) if text else {}


def sudo(*words, **options):
    return run("sudo", *words, **options)


def until(what, limit=30.0, every=0.1):
    """Waits until `what` answers something true and gives it back."""
    end = time.monotonic() + limit
    while time.monotonic() < end:
        found = what()
        if found:
            return found
        time.sleep(every)
    raise AssertionError(f"still not so after {limit} s: {getattr(what, '__doc__', None) or what}")


class Machine:
    def __init__(self, lab, record):
        self.lab, self.id = lab, record["id"]
        self.address = next(d["address"] for d in record["shape"]["devices"] if d["kind"] == "net")

    def record(self):
        return vx("machine", "get", self.id)

    def phase(self):
        return self.record()["phase"]

    def hibernate(self, wait=True):
        return vx("machine", "hibernate", self.id, *(["--wait"] if wait else []))

    def wake(self, wait=True, check=True):
        return run("vx", "--json", "machine", "wake", self.id, *(["--wait"] if wait else []), check=check)

    def tap(self):
        """The name virtax gives the device of this machine's net on the worker."""
        name = 0x811C9DC5
        for byte in f"{self.id}/eth0".encode():
            name = ((name ^ byte) * 0x01000193) & 0xFFFFFFFF
        return f"virtax-x{name:08x}"[:15]


class Client:
    """One TCP connection from one machine to another, never opened anew."""

    def __init__(self, source, target, idle=0, interval=0, probes=0):
        self.heard, self.new = [], threading.Condition()
        self.process = subprocess.Popen(
            ["vx", "machine", "exec", source.id, "--input", "--no-terminal", "--",
             "python3", "-u", "-c", CLIENT, target.address, str(idle), str(interval), str(probes)],
            stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, bufsize=1)
        threading.Thread(target=self._read, daemon=True).start()
        self.port = self.wait("open", 20)["port"]

    def _read(self):
        for line in self.process.stdout:
            with self.new:
                self.heard.append(json.loads(line))
                self.new.notify_all()

    def find(self, kind, **like):
        return [h for h in self.heard if h["kind"] == kind and all(h.get(k) == v for k, v in like.items())]

    def wait(self, kind, limit, **like):
        with self.new:
            if not self.new.wait_for(lambda: self.find(kind, **like), limit):
                tail = self.process.stderr.read() if self.process.poll() is not None else ""
                raise AssertionError(f"no {kind} {like} within {limit} s; last heard {self.heard[-3:]} {tail[-300:]}")
            return self.find(kind, **like)[-1]

    def _say(self, **what):
        self.process.stdin.write(json.dumps(what) + "\n")
        self.process.stdin.flush()

    def send(self, work=0):
        asked = uuid.uuid4().hex[:12]
        self._say(id=asked, **({"work": work} if work else {}))
        return asked

    def ask(self, limit=10):
        asked = self.send()
        answer = self.wait("reply", limit, id=asked)
        assert answer["echo"] == asked * 2, f"a wrong answer: {answer}"
        return answer

    def ended(self):
        return self.find("end")

    def established(self):
        before = len(self.find("state"))
        self._say(state=True)
        until(lambda: len(self.find("state")) > before, 10)
        return not self.ended() and self.find("state")[-1]["state"] == ESTABLISHED

    def close(self):
        self.process.kill()
        self.process.wait()


class Capture:
    """Every packet of `host` on any device, with the device and the direction it went."""

    def __init__(self, host):
        self.path = tempfile.mktemp(suffix=".pcap", dir="/tmp")
        self.process = subprocess.Popen(
            ["sudo", "tcpdump", "-i", "any", "-U", "-s", "200", "-w", self.path, "host", host, "and", "tcp"],
            stdout=subprocess.DEVNULL, stderr=subprocess.PIPE, text=True)
        self.process.stderr.readline()
        time.sleep(0.3)

    def stop(self):
        time.sleep(0.5)
        sudo("pkill", "-INT", "-f", self.path, check=False)
        self.process.wait(10)
        if os.environ.get("HOLDFAST_KEEP"):
            sudo("cp", self.path, os.environ["HOLDFAST_KEEP"])
        return self

    def close(self):
        self.stop()
        sudo("rm", "-f", self.path)

    def lines(self, expression=""):
        out = sudo("tcpdump", "-r", self.path, "-n", "-tt", "-v", *([expression] if expression else []), check=False).stdout
        return re.sub(r"\n\s+", " ", out).splitlines()


class Lab:
    def __init__(self):
        self.tag = f"hf-test-{uuid.uuid4().hex[:6]}"
        self.machines, self.clients = [], []
        self.network = vx("network", "create", "--name", self.tag)["id"]

    def start(self, *args, label=None, image=IMAGE):
        disk = vx("disk", "from-image", image, "--architecture", "arm64" if os.uname().machine == "aarch64" else "x86-64",
                  "--name", self.tag)["id"]
        vx("disk", "wait", disk)
        record = vx("machine", "create", disk, "--name", self.tag, "--cpus", "1", "--memory", "256M", "--net",
                    f"eth0={self.network}", *(["--label", label] if label else []), "--wait", "--", *args)
        machine = Machine(self, record if "shape" in record else vx("machine", "get", record["id"]))
        self.machines.append(machine)
        return machine

    def server(self, **options):
        return self.start("python3", "-u", "-c", SERVER, **options)

    def idler(self, **options):
        return self.start("sleep", "1000000", **options)

    def connect(self, source, target, **keepalive):
        end = time.monotonic() + 15
        while True:
            try:
                client = Client(source, target, **keepalive)
                break
            except AssertionError:
                if time.monotonic() > end:
                    raise
        self.clients.append(client)
        return client

    def close(self):
        if os.environ.get("HOLDFAST_LEAVE"):
            print("left:", *(f"{m.id} {m.address} {m.tap()}" for m in self.machines))
            return
        for client in self.clients:
            client.close()
        for machine in self.machines:
            run("vx", "machine", "stop", machine.id, "--force", "--wait", check=False)
            run("vx", "machine", "remove", machine.id, "--disks", "all", check=False)
        run("vx", "network", "remove", self.network, check=False)
