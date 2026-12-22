#!/usr/bin/env python3
"""Breaks the rule on purpose, one way at a time, in a copy, and checks that the test meant to notice does.

    tests/mutants.py            from the root of the project
"""

import pathlib
import shutil
import subprocess
import sys
import tempfile

ROOT = pathlib.Path(__file__).resolve().parent.parent
RULE = "src/bpf/rule.h"
P1 = "an_answer_never_acknowledges_more_than_the_machine_did"
P2 = "news_always_wakes_the_machine"
P3 = "a_probe_is_always_answered_and_the_answer_taken"

MUTANTS = [
    (P1, "acknowledge all the peer sent", RULE,
     "answer->ack = connection->machine_ack;", "answer->ack = connection->peer_next;"),
    (P1, "count what the machine sent as acknowledged", RULE,
     "if (first || hf_after(segment->ack, connection->machine_ack))\n\t\tconnection->machine_ack = segment->ack;",
     "connection->machine_ack = segment->ack + segment->length;"),
    (P2, "overlook a changed window", RULE, " || segment->window != connection->peer_window", ""),
    (P2, "overlook a further acknowledgement", RULE, "hf_after(segment->ack, connection->peer_ack) || ", ""),
    (P2, "compare numbers that go round as plain ones", RULE, "return (__s32)(one - other) > 0;", "return one > other;"),
    (P2, "overlook a close", RULE, "(segment->flags & ~HF_PSH) != HF_ACK", "(segment->flags & HF_SYN)"),
    (P3, "answer no probe that carries its byte", RULE,
     "return segment->seq == connection->machine_ack ? HF_HOLD : HF_ANSWER;",
     "return segment->seq == connection->machine_ack || segment->length ? HF_HOLD : HF_ANSWER;"),
    (P3, "take the machine's place back when it repeats itself", RULE,
     "if (first || hf_after(next, connection->machine_next))\n\t\tconnection->machine_next = next;",
     "connection->machine_next = next;"),
]


def main():
    missed = 0
    with tempfile.TemporaryDirectory() as scratch:
        copy = pathlib.Path(scratch) / "holdfast"
        shutil.copytree(ROOT, copy, ignore=shutil.ignore_patterns("target", ".git", ".scratch"))
        for test, what, file, old, new in MUTANTS:
            whole = (ROOT / file).read_text()
            if whole.count(old) != 1:
                sys.exit(f"{what}: the line to break stands {whole.count(old)} times in {file}")
            (copy / file).write_text(whole.replace(old, new))
            done = subprocess.run(["cargo", "test", "--lib", "--", test], cwd=copy, capture_output=True, text=True,
                                  env={**__import__("os").environ, "CARGO_TARGET_DIR": str(ROOT / "target/mutants"),
                                       "PROPTEST_FAILURE_PERSISTENCE": "off"})
            noticed = f"{test} ... FAILED" in done.stdout
            missed += not noticed
            print(("noticed " if noticed else "MISSED  ") + f"{what}  ({test})", flush=True)
            if not noticed:
                print(done.stdout[-600:], done.stderr[-1200:])
            (copy / file).write_text(whole)
    print(f"{len(MUTANTS) - missed} of {len(MUTANTS)} noticed")
    return 1 if missed else 0


if __name__ == "__main__":
    sys.exit(main())
