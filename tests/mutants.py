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
LIFE = "src/life.rs"
S1 = "every_request_is_answered_in_the_end"
S2 = "no_wake_is_sent_before_the_machine_rests"
S3 = "nothing_sleeps_on_once_it_is_to_go"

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
     "return segment->length <= 1 ? HF_ANSWER : HF_HOLD_WAKE;", "return !segment->length ? HF_ANSWER : HF_HOLD_WAKE;"),
    (P3, "take the machine's place back when it repeats itself", RULE,
     "if (first || hf_after(next, connection->machine_next))\n\t\tconnection->machine_next = next;",
     "connection->machine_next = next;"),
    (S1, "let the machine go while an order to hibernate may still be taken up", LIFE,
     "(Phase::Running, Phase::Running) if facts.unsettled => &[],", ""),
    (S1, "leave a sleeping machine asleep when something arrives", LIFE,
     "if facts.news || !facts.managed => &[Wake],", "if !facts.managed => &[Wake],"),
    (S3, "leave a machine asleep that is to be let go", LIFE,
     "if facts.news || !facts.managed => &[Wake],", "if facts.news => &[Wake],"),
    (S1, "guard it only once it was told to hibernate", LIFE, "&[Record, Guard, Hibernate]", "&[Record, Hibernate, Guard]"),
    (S1, "forget it before its packets are let through", LIFE, "&[Attach, Release, Forget]", "&[Attach, Forget]"),
    (S1, "let its packets through before its new tap is watched", LIFE, "&[Attach, Release, Forget]", "&[Release, Attach, Forget]"),
    (S2, "wake it as soon as something arrives", LIFE,
     "(Phase::Hibernated, Phase::Hibernated) if facts.news || !facts.managed => &[Wake],", "_ if facts.news => &[Wake],"),
    ("it_is_not_let_go_while_it_still_rests", "let a resting machine go as soon as someone stops it", LIFE,
     "(Phase::Hibernated, _) | (Phase::Running, Phase::Hibernated) => &[],",
     "(Phase::Hibernated, Phase::Running) | (Phase::Running, Phase::Hibernated) => &[],"),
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
