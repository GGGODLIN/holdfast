"""T2 and T4: requests sent to a machine that sleeps, or is just falling asleep, are all answered on the one connection.

HOLDFAST_ROUNDS and HOLDFAST_RACES set how many of each; ticket 08 runs 100 and 200.
"""

import json
import os
import random
import subprocess
import threading
import time
import unittest

from lab import Capture, Lab, until
from test_gate import MANUAL, manual

ROUNDS = int(os.environ.get("HOLDFAST_ROUNDS", 20))
RACES = int(os.environ.get("HOLDFAST_RACES", 60))


class Keeper:
    """`manual keep`: the daemon's own loop for one machine, told by hand when the machine is idle."""

    def __init__(self, machine):
        self.log = open(f"/tmp/keeper-{machine.id}.log", "w")
        self.process = subprocess.Popen(
            ["sudo", "--preserve-env=VIRTAX_API,VIRTAX_API_KEY", MANUAL, "keep", machine.id],
            stdin=subprocess.PIPE, stdout=self.log, stderr=subprocess.STDOUT, text=True, bufsize=1)
        time.sleep(0.5)
        assert self.process.poll() is None, open(self.log.name).read()

    def sleep(self):
        self.process.stdin.write("sleep\n")

    def close(self):
        self.process.stdin.close()
        self.process.wait(10)
        self.log.close()


class Wake(unittest.TestCase):
    def setUp(self):
        self.lab = Lab()
        self.addCleanup(self.lab.close)
        self.server, self.idler = self.lab.server(), self.lab.idler()
        self.addCleanup(manual, "detach", check=False)
        self.keeper = Keeper(self.server)
        self.addCleanup(self.keeper.close)
        self.client = self.lab.connect(self.idler, self.server)
        self.client.ask()
        self.capture = Capture(self.server.address)
        self.addCleanup(self.capture.close)

    def tap(self):
        try:
            return open(f"/sys/class/net/{self.server.tap()}/ifindex").read()
        except OSError:  # gone, or going while it is read
            return None

    def rest(self):
        self.keeper.sleep()
        until(lambda: self.server.phase() == "hibernated", 20, every=0.02)

    def unharmed(self):
        self.assertEqual(self.client.ended(), [])
        resets = self.capture.stop().lines("tcp[tcpflags] & tcp-rst != 0")
        self.assertEqual(resets, [], "somebody reset the connection")
        ports = self.capture.lines("tcp[tcpflags] & tcp-syn != 0")
        self.assertEqual(ports, [], "somebody connected anew")

    def test_t2_a_request_to_a_sleeping_machine_is_answered(self):
        waits = []
        for _ in range(ROUNDS):
            self.rest()
            time.sleep(random.uniform(0, 1))
            self.assertEqual(self.server.phase(), "hibernated", "woken by nobody's request")
            asked = time.time()
            waits.append(self.client.ask(limit=30)["at"] - asked)
        self.unharmed()
        waits.sort()
        print(f"{ROUNDS} of {ROUNDS} answered; from request to answer {waits[0]:.2f} to {waits[-1]:.2f} s, "
              f"half within {waits[len(waits) // 2]:.2f} s")

    def test_t4_a_request_while_it_falls_asleep_is_answered(self):
        late, asked = [], []
        for number in range(RACES):
            # Every other one is work the machine has just taken up when it is told to sleep.
            offset, work = (random.uniform(-1, 1), 0) if number % 2 else (random.uniform(-0.3, -0.05), 0.4)
            sent = {}

            def send():
                sent.update(id=self.client.send(work=work), at=time.time())

            tap = self.tap()
            timer = threading.Timer(1 + offset, send)
            timer.start()
            time.sleep(1)
            told = time.time()
            self.keeper.sleep()
            timer.join()
            answer = self.client.wait("reply", 30, id=sent["id"])
            self.assertEqual(answer["echo"], sent["id"] * 2)
            asked.append(sent["id"])
            if sent["at"] < told and answer["at"] > sent["at"] + work + 0.25:
                late.append((sent["at"], told))
            # The cluster takes its tap away when it sleeps and gives it a new one when it wakes.
            until(lambda: self.tap() != tap, 20)
            # Answered before it slept, it sleeps on: the next round is to find it awake.
            self.client.ask(30)
            until(lambda: self.server.phase() == "running", 20)
        self.unharmed()
        self.assertEqual(len({h["id"] for h in self.client.find("reply")} & set(asked)), RACES)
        # Those the machine acknowledged before it was told to sleep, and answered only once it had slept and woken.
        acks = self.capture.lines(f"src host {self.server.address} and tcp[tcpflags] = tcp-ack")
        acks = [float(line.split()[0]) for line in acks]
        half_done = sum(any(began < at < told for at in acks) for began, told in late)
        print(f"{RACES} of {RACES} answered; {half_done} had been taken by the machine before it slept")

    def test_many_requests_at_once_wake_it_once(self):
        connections = [self.client] + [self.lab.connect(self.idler, self.server) for _ in range(7)]
        for connection in connections:
            connection.ask()
        self.rest()
        began = self.woken()
        asked = [(connection, connection.send()) for connection in connections for _ in range(3)]
        for connection, one in asked:
            self.assertEqual(connection.wait("reply", 30, id=one)["echo"], one * 2)
        time.sleep(2)
        self.assertEqual(self.woken() - began, 1)
        self.assertEqual([connection.ended() for connection in connections], [[]] * 8)

    def woken(self):
        """How often it was woken, by the keeper's own account."""
        lines = open(self.keeper.log.name).read().splitlines()
        return sum(json.loads(line)["stage"] == "waking" for line in lines if line.startswith("{"))

    def test_it_is_answered_for_again_each_time_it_sleeps(self):
        asks = self.lab.connect(self.idler, self.server, idle=1, interval=1, probes=3)
        for _ in range(4):
            asks.ask()
            self.rest()
            time.sleep(6)
            self.assertEqual(self.server.phase(), "hibernated", "a probe woke it")
            self.assertTrue(asks.established())
        asks.ask()


if __name__ == "__main__":
    unittest.main(verbosity=2)
