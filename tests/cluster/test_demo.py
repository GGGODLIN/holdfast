"""What `holdfast demo` says must be what the packets say, and it leaves nothing behind."""

import json
import signal
import subprocess
import time
import unittest

from lab import TAPS, sudo, until, vx
from test_idle import HOLDFAST, holdfast


def names(kind):
    return [one["id"] for one in vx(kind, "list")[f"{kind}s"] if one.get("name") == "holdfast-demo"]


class Demo(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        holdfast("start", "--idle", "5")
        cls.addClassCleanup(holdfast, "remove", check=False)

    def nothing_left(self):
        for kind in ("machine", "disk", "network"):
            self.assertEqual(names(kind), [], kind)

    def test_its_numbers_are_those_of_the_wire(self):
        for number in range(2):
            path = f"/tmp/demo-{number}.json"
            said = holdfast("demo", "--asleep", "12", "--record", path).stdout
            sudo("chmod", "a+r", path)
            told = json.load(open(path))
            alone, kept = told["legs"]
            self.assertEqual((kept["outcome"]["asked"], kept["outcome"]["answered"]), (10, 10))
            self.assertEqual((kept["outcome"]["resets"], kept["outcome"]["ended"]), (0, None))
            self.assertIn("10 of 10", said)
            self.assertIn(f"{alone['outcome']['answered']} of {alone['outcome']['asked']}", said)
            for leg in (alone, kept):
                self.assertGreater(len(leg["packets"]), 20)
                answers = {(p["from"], p["length"]) for p in leg["packets"] if p["length"] and p["from"].startswith(leg["server"])}
                self.assertTrue(answers)
            strays = [[p for p in leg["packets"] if not p["device"].startswith(TAPS)] for leg in (alone, kept)]
            self.assertTrue(strays[0], "without Holdfast a probe was to leave: is the test sound?")
            self.assertEqual(strays[1], [], "with Holdfast something left the machines' own devices")
            self.assertNotRegex(json.dumps(told), "/home/|/root/|vtx_|api-key")
            self.nothing_left()
        print(said[said.index("hibernated alone"):])

    def test_stopped_by_hand_it_cleans_up(self):
        process = subprocess.Popen(["sudo", HOLDFAST, "demo"], stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
        until(lambda: names("machine"), 60)
        time.sleep(3)
        sudo("pkill", "-INT", "-f", "holdfast demo$")
        process.communicate(timeout=60)
        self.assertNotEqual(process.returncode, 0)
        self.nothing_left()


if __name__ == "__main__":
    unittest.main(verbosity=2)
