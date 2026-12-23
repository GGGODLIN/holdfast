#!/bin/bash
# The whole acceptance on this worker, at full size: about 40 minutes. Only on a single-node cluster made for it: it stops
# and starts virtax's own services. Needs root through sudo, vx, tcpdump, bpftool and nft, and VIRTAX_API and VIRTAX_API_KEY
# set. The machines, disks and networks it makes are removed again.
set -uo pipefail
cd "$(dirname "$0")/../.."
cargo build --quiet && cargo build --quiet --example manual || exit 1
cd tests/cluster
failed=0
for one in test_gate test_wake test_idle test_leave test_demo test_long_sleep; do
	echo "== $one $(date +%T)"
	HOLDFAST_ROUNDS=100 HOLDFAST_RACES=200 HOLDFAST_MACHINES=5 HOLDFAST_SLEEP=600 \
		python3 -W ignore $one.py 2>&1 | grep -vE '^$|^-+$|^ +[0-9.]+ s  ' || failed=1
done
echo "== done $(date +%T), $([ $failed = 0 ] && echo everything passed || echo SOMETHING FAILED)"
exit $failed
