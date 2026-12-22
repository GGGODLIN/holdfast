"""T5 and T7: which machines sleep by themselves, which do not, and what is said of them.

HOLDFAST_MACHINES sets how many sleep at once; the full run has 5.
"""

import json
import os
import time
import unittest

from lab import Lab, run, sudo, until, vx
from test_gate import ROOT, manual

HOLDFAST = os.environ.get("HOLDFAST", str(ROOT / "target/debug/holdfast"))
IDLE = 4
MACHINES = int(os.environ.get("HOLDFAST_MACHINES", 2))
ON = "holdfast=on"

# Keeps a connection to the outside open until it is told to end by the file it leaves.
OUTWARD = "import socket, time; s = socket.create_connection(('1.1.1.1', 443)); open('/tmp/out', 'w').close(); time.sleep(600)"

# The first fragment of a TCP segment, and never the rest.
FRAGMENT = """import socket, struct, sys
to = socket.inet_aton(sys.argv[1])
head = struct.pack("!BBHHHBBH4s4s", 0x45, 0, 0, 7, 0x2000, 64, 6, 0, bytes(4), to)
socket.socket(socket.AF_INET, socket.SOCK_RAW, socket.IPPROTO_RAW).sendto(head + bytes(24), (sys.argv[1], 0))
"""


def holdfast(*words, check=True, env=True):
    return sudo(*(["--preserve-env=VIRTAX_API,VIRTAX_API_KEY"] if env else []), HOLDFAST, *words, check=check)


def status(machine):
    return json.loads(holdfast("status", "--json").stdout).get(machine.id, {})


def label(machine, on=True):
    vx("machine", "update", machine.id, *(["--label", ON] if on else ["--no-labels"]))


class Idle(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        holdfast("start", "--idle", str(IDLE))
        cls.addClassCleanup(manual, "detach", check=False)
        cls.addClassCleanup(sudo, "systemctl", "disable", "--now", "holdfast", check=False)

    def setUp(self):
        self.lab = Lab()
        self.addCleanup(self.lab.close)

    def stays_awake(self, machine, why, long=3 * IDLE):
        end = time.monotonic() + long
        seen = set()
        while time.monotonic() < end:
            self.assertEqual(machine.phase(), "running")
            seen.add(status(machine).get("why", ""))
            time.sleep(0.5)
        self.assertTrue(any(why in one for one in seen), f"it said {seen}")

    def sleeps(self, machine, limit=IDLE + 10):
        until(lambda: machine.phase() == "hibernated", limit)
        until(lambda: status(machine).get("stage") == "asleep", 10)

    def test_only_a_labelled_machine_sleeps(self):
        on, off, client = self.lab.server(label=ON), self.lab.server(), self.lab.idler()
        to_on, to_off = self.lab.connect(client, on), self.lab.connect(client, off)
        to_on.ask(), to_off.ask()
        self.sleeps(on)
        self.assertEqual(off.phase(), "running")
        self.assertEqual(status(off), {})
        self.assertIn(on.id, holdfast("status").stdout)
        to_on.ask(30)
        # Without its label it is woken, though nobody asks it anything, and then left awake.
        self.sleeps(on)
        label(on, False)
        until(lambda: on.phase() == "running", 15)
        to_on.ask()
        time.sleep(3 * IDLE)
        self.assertEqual(on.phase(), "running")
        self.assertEqual(status(on), {})
        self.assertEqual(to_on.ended() + to_off.ended(), [])

    def test_work_without_traffic_keeps_it_awake(self):
        machine = self.lab.server(label=ON)
        run("vx", "machine", "exec", machine.id, "--", "sh", "-c", "(timeout 25 sh -c 'while :; do :; done') >/dev/null 2>&1 &")
        self.stays_awake(machine, "processors are")

    def test_a_request_in_progress_keeps_it_awake_until_it_is_answered(self):
        server, client = self.lab.server(label=ON), self.lab.idler()
        connection = self.lab.connect(client, server)
        asked = connection.send(work=3 * IDLE + 2)
        self.stays_awake(server, "waits for its answer")
        connection.wait("reply", 10, id=asked)
        self.sleeps(server)

    def test_a_connection_it_cannot_answer_for_keeps_it_awake(self):
        outward, server, client = self.lab.server(), self.lab.server(), self.lab.idler()
        # Opened before anyone watched it, and silent since.
        before = self.lab.connect(client, server)
        time.sleep(1)
        label(server), label(outward)
        until(lambda: status(server) and status(outward), 10)
        run("vx", "machine", "exec", outward.id, "--", "sh", "-c", f"(python3 -c \"{OUTWARD}\") >/dev/null 2>&1 &")
        until(lambda: run("vx", "machine", "exec", outward.id, "--", "ls", "/tmp/out", check=False).returncode == 0, 15)
        self.stays_awake(outward, "only one side of its connection with 1.1.1.1:443")
        self.stays_awake(server, "nothing passed yet", 1)
        before.ask()
        self.sleeps(server)
        before.ask(30)

    def test_several_sleep_and_wake_each_on_its_own(self):
        servers, client = [self.lab.server(label=ON) for _ in range(MACHINES)], self.lab.idler()
        # Opened, and never used before they sleep.
        connections = [self.lab.connect(client, server, idle=2, interval=2, probes=3) for server in servers]
        for server in servers:
            self.sleeps(server)
        time.sleep(8)
        self.assertEqual([server.phase() for server in servers], ["hibernated"] * MACHINES)
        asked = [connection.send() for connection in connections]
        for connection, one in zip(connections, asked):
            self.assertEqual(connection.wait("reply", 30, id=one)["echo"], one * 2)
        print(f"{MACHINES} asleep at once, each asked at the same moment: all answered")

    def test_tcp_it_cannot_read_wakes_it_and_a_ping_does_not(self):
        server, client = self.lab.server(label=ON), self.lab.idler()
        connection = self.lab.connect(client, server)
        connection.ask()
        self.sleeps(server)
        run("vx", "machine", "exec", client.id, "--", "ping", "-c", "3", "-W", "1", server.address, check=False)
        time.sleep(3)
        self.assertEqual(server.phase(), "hibernated")
        run("vx", "machine", "exec", client.id, "--", "python3", "-c", FRAGMENT, server.address)
        until(lambda: server.phase() == "running", 10)
        connection.ask()

    def test_what_its_user_put_away_is_left_alone(self):
        server, client = self.lab.server(label=ON), self.lab.idler()
        until(lambda: status(server), 10)
        server.hibernate()
        until(lambda: "by its user" in status(server).get("why", ""), 10)
        run("vx", "machine", "exec", client.id, "--", "ping", "-c", "3", "-W", "1", server.address, check=False)
        time.sleep(3)
        self.assertEqual(server.phase(), "hibernated")
        server.wake()
        self.sleeps(server)

    def test_a_silent_control_api_changes_nothing(self):
        server, client = self.lab.server(label=ON), self.lab.idler()
        connection = self.lab.connect(client, server)
        connection.ask()
        self.sleeps(server)
        # The daemon alone, which runs as root, is cut off: the client is reached through the same API.
        sudo("nft", "add", "table", "ip", "hf_deaf")
        try:
            sudo("nft", "add", "chain", "ip", "hf_deaf", "out", "{ type filter hook output priority 0; }")
            sudo("nft", "add", "rule", "ip", "hf_deaf", "out", "meta", "skuid", "0", "tcp", "dport", "7400", "drop")
            time.sleep(8)
            self.assertEqual(status(server)["stage"], "asleep", "not to hear of it is not to hear that it is gone")
            asked = connection.send()
            time.sleep(4)
        finally:
            sudo("nft", "delete", "table", "ip", "hf_deaf")
        connection.wait("reply", 60, id=asked)
        self.assertEqual(connection.ended(), [])

    def test_it_says_what_is_missing(self):
        said = run(HOLDFAST, "start", check=False)
        self.assertNotEqual(said.returncode, 0)
        self.assertIn("not run as root", said.stderr)
        said = holdfast("start", check=False, env=False)
        self.assertIn("VIRTAX_API and VIRTAX_API_KEY is not set", said.stderr)
        for odd in ("0", "-1", "soon"):
            self.assertIn("invalid value", holdfast("start", f"--idle={odd}", check=False).stderr)


if __name__ == "__main__":
    unittest.main(verbosity=2)
