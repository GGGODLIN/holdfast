"""Ticket 01: is there a place in the packet path for Holdfast at all?"""

import json
import os
import pathlib
import time
import unittest

from lab import TAPS, Capture, Lab, run, sudo, until

ROOT = pathlib.Path(__file__).resolve().parents[2]
MANUAL = os.environ.get("HOLDFAST_MANUAL", str(ROOT / "target/debug/examples/manual"))


def manual(*words, check=True):
    return sudo(MANUAL, *words, check=check).stdout


def programs_at(device):
    found = json.loads(sudo("bpftool", "-j", "net", "show", "dev", device).stdout)[0]["tc"]
    return [p["name"] for p in found if p["kind"] == "tcx/ingress"]


class Gate(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.lab = Lab()
        cls.addClassCleanup(cls.lab.close)
        cls.server, cls.idler = cls.lab.server(), cls.lab.idler()
        if os.environ.get("HOLDFAST_WITHOUT") != "1":
            manual("manage", cls.server.address)
            cls.addClassCleanup(manual, "detach", check=False)

    def test_1_we_run_before_virtax_and_traffic_still_flows(self):
        for machine in (self.server, self.idler):
            self.assertEqual(programs_at(machine.tap()), ["holdfast_tap", "at_the_machine"])
        client = self.lab.connect(self.idler, self.server)
        for _ in range(20):
            client.ask()

    def test_2_a_probe_to_a_sleeping_machine_is_answered(self):
        client = self.lab.connect(self.idler, self.server, idle=2, interval=2, probes=3)
        client.ask()
        capture = Capture(self.server.address)
        self.addCleanup(capture.close)
        if os.environ.get("HOLDFAST_WITHOUT") != "1":
            manual("guard", self.server.address)
        self.server.hibernate()
        time.sleep(20)
        still = client.established()
        self.server.wake()
        if os.environ.get("HOLDFAST_WITHOUT") != "1":
            manual("attach")
            manual("unguard", self.server.address)
        capture.stop()
        leaked = [l for l in capture.lines(f"dst host {self.server.address}") if not l.split()[1].startswith(TAPS)]
        self.assertTrue(still, f"the client's connection ended: {client.ended()}")
        self.assertEqual(leaked, [], "packets for the sleeping machine left the machines' own devices")
        client.ask()

    def test_3_a_wake_is_refused_until_the_machine_is_hibernated(self):
        self.server.hibernate(wait=False)
        early = self.server.wake(wait=False, check=False)
        print("early wake:", early.returncode, (early.stdout + early.stderr).strip()[:300])
        self.assertNotEqual(early.returncode, 0)
        until(lambda: self.server.phase() == "hibernated")
        self.assertEqual(self.server.wake().returncode, 0)

    def test_4_the_tap_is_a_new_one_after_a_wake(self):
        index = lambda: int(open(f"/sys/class/net/{self.server.tap()}/ifindex").read())
        before = index()
        self.server.hibernate()
        self.assertFalse(os.path.exists(f"/sys/class/net/{self.server.tap()}"))
        self.server.wake()
        self.assertNotEqual(index(), before)
        self.assertEqual(programs_at(self.server.tap()), ["at_the_machine"], "nothing re-attaches by itself")
        manual("attach")
        self.assertEqual(programs_at(self.server.tap()), ["holdfast_tap", "at_the_machine"])


if __name__ == "__main__":
    unittest.main(verbosity=2)
