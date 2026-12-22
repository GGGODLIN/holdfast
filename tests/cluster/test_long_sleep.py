"""T3: a machine sleeps for ten minutes; its clients ask whether it is there every five seconds.

Three connections sleep at once: one as they come, one whose client leaves no checksum to the card, and one to a
machine Holdfast does not manage, whose packets are merely dropped: what happens when nobody answers.
"""

import os
import time
import unittest

from lab import Capture, Lab, run, sudo
from test_gate import manual

SLEEP = int(os.environ.get("HOLDFAST_SLEEP", 600))
KEEPALIVE = {"idle": 5, "interval": 5, "probes": 3}

# What `ethtool -K eth0 tx off` does, for an image without it.
CHECKSUMS_ITSELF = """
import array, fcntl, socket, struct
value = array.array("B", struct.pack("II", 0x17, 0))
fcntl.ioctl(socket.socket(), 0x8946, struct.pack("16sP", b"eth0", value.buffer_info()[0]))
value = array.array("B", struct.pack("II", 0x16, 0))
fcntl.ioctl(socket.socket(), 0x8946, struct.pack("16sP", b"eth0", value.buffer_info()[0]))
print(struct.unpack("II", value.tobytes())[1])
"""


class LongSleep(unittest.TestCase):
    def test_ten_minutes_with_nobody_woken(self):
        lab = Lab()
        self.addCleanup(lab.close)
        managed, unanswered, client, plain = lab.server(), lab.server(), lab.idler(), lab.idler()
        said = run("vx", "machine", "exec", plain.id, "--", "python3", "-c", CHECKSUMS_ITSELF).stdout.strip()
        self.assertEqual(said, "0", "the client's checksums are still left to the card")
        manual("manage", managed.address)
        self.addCleanup(manual, "detach", check=False)
        sudo("nft", "add", "table", "ip", "hf_control")
        self.addCleanup(sudo, "nft", "delete", "table", "ip", "hf_control")
        sudo("nft", "add", "chain", "ip", "hf_control", "asleep", "{ type filter hook forward priority -300; }")
        sudo("nft", "add", "rule", "ip", "hf_control", "asleep", "iifname", "virtax-net0", "ip", "daddr",
             unanswered.address, "drop")

        answered = lab.connect(client, managed, **KEEPALIVE)
        itself = lab.connect(plain, managed, **KEEPALIVE)
        control = lab.connect(client, unanswered, **KEEPALIVE)
        for connection in (answered, itself, control):
            connection.ask()
        capture = Capture(managed.address)
        self.addCleanup(capture.close)
        manual("guard", managed.address)
        managed.hibernate(), unanswered.hibernate()
        asleep = time.monotonic()
        while time.monotonic() < asleep + SLEEP:
            time.sleep(min(15, SLEEP))
            self.assertFalse(answered.ended() or itself.ended(), f"after {time.monotonic() - asleep:.0f} s")
        self.assertTrue(answered.established() and itself.established())
        self.assertEqual(managed.phase(), "hibernated")
        self.assertTrue(control.ended(), "with nobody to answer the connection was to end: is the test sound?")

        managed.wake()
        manual("unguard", managed.address)
        answered.ask(), itself.ask()
        capture.stop()
        probes = capture.lines(f"dst host {managed.address} and tcp[tcpflags] = tcp-ack")
        self.assertGreater(len(probes), 2 * SLEEP // 5 * 0.8, "too few probes for this to say anything")
        print(f"slept {SLEEP} s; {len(probes)} probes seen; without answers: {control.ended()[0]['why']}")


if __name__ == "__main__":
    unittest.main(verbosity=2)
