"""T6: the daemon dies while machines sleep, will not come back at all, or is taken away for good."""

import time
import unittest

from lab import Lab, run, sudo, until
from test_gate import programs_at
from test_idle import IDLE, ON, holdfast, status

KEEPALIVE = {"idle": 2, "interval": 2, "probes": 3}


def exists(path):
    return sudo("test", "-e", path, check=False).returncode == 0


class Leave(unittest.TestCase):
    def setUp(self):
        self.lab = Lab()
        self.addCleanup(self.lab.close)
        self.addCleanup(holdfast, "remove", check=False)
        self.addCleanup(sudo, "systemctl", "unmask", "--runtime", "holdfast", check=False)
        holdfast("start", "--idle", str(IDLE))
        self.server, self.client = self.lab.server(label=ON), self.lab.idler()
        self.connection = self.lab.connect(self.client, self.server, **KEEPALIVE)
        self.connection.ask()
        self.rest()

    def rest(self):
        until(lambda: self.server.phase() == "hibernated", IDLE + 12)

    def kill(self):
        sudo("systemctl", "kill", "--signal=KILL", "holdfast")

    def test_a_request_after_the_daemon_was_killed_is_answered(self):
        runs = sudo("sh", "-c", "readlink /proc/$(systemctl show -p MainPID --value holdfast)/exe").stdout.strip()
        self.assertEqual(runs, "/usr/local/lib/holdfast/holdfast", "it needs what its user built to stay")
        for moment in range(3):
            self.kill()
            time.sleep(moment * 0.7)
            self.connection.ask(30)
            self.rest()
        self.assertEqual(self.connection.ended(), [])

    def test_killed_while_it_puts_a_machine_to_sleep(self):
        for wait in (IDLE - 0.5, IDLE, IDLE + 0.3, IDLE + 0.6, IDLE + 1):
            self.connection.ask(30)
            time.sleep(wait)
            self.kill()
            self.connection.ask(40)
        self.assertEqual(self.connection.ended(), [])
        self.rest()

    def test_all_are_woken_when_the_daemon_cannot_come_back(self):
        for _ in range(14):
            self.kill()
            time.sleep(1.4)
            if sudo("systemctl", "is-failed", "holdfast", check=False).stdout.strip() == "failed":
                break
        else:
            self.fail("systemd never gave it up")
        until(lambda: self.server.phase() == "running", 40)
        self.connection.ask()
        time.sleep(2 * IDLE)
        self.assertEqual(self.server.phase(), "running", "nobody is there to put it to sleep")
        self.assertEqual(self.connection.ended(), [])

    def test_nothing_is_left_after_it_is_removed(self):
        holdfast("remove")
        self.assertEqual(self.server.phase(), "running")
        self.connection.ask()
        for machine in (self.server, self.client):
            self.assertEqual(programs_at(machine.tap()), ["at_the_machine"])
        for path in ("/sys/fs/bpf/holdfast", "/usr/local/lib/holdfast", "/etc/holdfast", "/var/lib/holdfast", "/run/holdfast",
                     "/etc/systemd/system/holdfast.service", "/etc/systemd/system/holdfast-let-go.service"):
            self.assertFalse(exists(path), path)
        units = sudo("systemctl", "list-units", "--all", "--no-legend", "holdfast*").stdout
        self.assertEqual(units.strip(), "")
        self.assertEqual(run("systemctl", "is-active", "virtax-worker").stdout.strip(), "active")
        holdfast("remove")
        self.assertEqual(self.connection.ended(), [])

    def test_a_machine_that_cannot_be_woken_keeps_its_guard(self):
        sudo("systemctl", "stop", "virtax-worker")
        try:
            said = holdfast("remove", check=False)
            self.assertNotEqual(said.returncode, 0)
            self.assertIn(self.server.id, said.stderr)
            self.assertTrue(exists("/sys/fs/bpf/holdfast"))
        finally:
            sudo("systemctl", "start", "virtax-worker")
        # Nor does it leave when it cannot even ask; it says who is concerned.
        sudo("systemctl", "stop", "virtax-control")
        try:
            said = holdfast("remove", check=False)
            self.assertNotEqual(said.returncode, 0)
            self.assertIn(self.server.id, said.stderr)
        finally:
            sudo("systemctl", "start", "virtax-control")
        until(lambda: run("vx", "machine", "list", check=False).returncode == 0, 30)
        # The test's own client is reached through that worker and is gone with it.
        holdfast("remove")
        self.assertEqual(self.server.phase(), "running")
        self.lab.connect(self.client, self.server).ask()

    def test_a_machine_removed_while_the_daemon_was_away_leaves_no_guard(self):
        sudo("systemctl", "kill", "--signal=STOP", "holdfast")
        run("vx", "machine", "stop", self.server.id, "--force", "--wait")
        run("vx", "machine", "remove", self.server.id, "--disks", "all")
        self.kill()
        holdfast("remove")
        self.assertFalse(exists("/sys/fs/bpf/holdfast"))

    def test_what_its_user_put_away_stays_so(self):
        other = self.lab.server(label=ON)
        until(lambda: status(other), 10)
        other.hibernate()
        holdfast("remove")
        self.assertEqual(other.phase(), "hibernated")
        self.assertEqual(self.server.phase(), "running")

    def test_a_broken_record_does_not_lose_a_machine(self):
        sudo("sh", "-c", f"printf broken > /var/lib/holdfast/{self.server.id}")
        self.kill()
        self.connection.ask(40)
        self.rest()
        # Not even its whole loss does: the packet program knows whom it guards.
        sudo("sh", "-c", "rm -f /var/lib/holdfast/*")
        self.kill()
        self.connection.ask(40)
        said = sudo("journalctl", "-u", "holdfast", "-n", "60", "--no-pager", "-o", "cat").stdout
        self.assertIn(f"{self.server.id} is not in the record", said)
        self.assertEqual(self.connection.ended(), [])


if __name__ == "__main__":
    unittest.main(verbosity=2)
