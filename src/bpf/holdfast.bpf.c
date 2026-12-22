/* SPDX-License-Identifier: Apache-2.0 OR GPL-2.0 */
/* Runs on what every machine sends, before virtax's own program does. A packet of no managed machine goes on to
 * virtax untouched; for the others `rule.h` says what becomes of them. */
#include <linux/bpf.h>
#include <linux/if_ether.h>
#include <linux/in.h>
#include <linux/ip.h>
#include <bpf/bpf_endian.h>
#include <bpf/bpf_helpers.h>

#include "rule.h"

#define IP_AT ETH_HLEN
#define TCP_AT (IP_AT + (int)sizeof(struct iphdr))
#define FRAGMENT 0x3fff

struct machine {
	__u32 guarded;
	__u32 news; /* something was held that the machine has to deal with itself */
	__u64 answered;
	__u64 held;
	__u64 slept; /* how often it was guarded */
};

struct connection {
	struct hf_connection both;
	__u32 pad;
	__u64 used; /* when something other than a bare acknowledgement last passed, by the clock that stops in sleep */
};

struct key {
	__be32 machine;
	__be32 peer;
	__u8 machine_port[2];
	__u8 peer_port[2];
};

/* By the address of its net. */
struct {
	__uint(type, BPF_MAP_TYPE_HASH);
	__uint(max_entries, 4096);
	__type(key, __be32);
	__type(value, struct machine);
	__uint(pinning, LIBBPF_PIN_BY_NAME);
} hf_machines SEC(".maps");

struct {
	__uint(type, BPF_MAP_TYPE_HASH);
	__uint(max_entries, 65536);
	__uint(map_flags, BPF_F_NO_PREALLOC);
	__type(key, struct key);
	__type(value, struct connection);
	__uint(pinning, LIBBPF_PIN_BY_NAME);
} hf_connections SEC(".maps");

/* The address of each machine that has news, once until it is let go: so that it is woken at once. What counts is
 * `news` itself, which stays when nobody reads this. */
struct {
	__uint(type, BPF_MAP_TYPE_RINGBUF);
	__uint(max_entries, 65536);
	__uint(pinning, LIBBPF_PIN_BY_NAME);
} hf_news SEC(".maps");

/* Keeps a packet from the machine; with `wake`, says that there is news for it. */
static __always_inline int hold(struct machine *machine, __be32 address, int wake)
{
	__sync_fetch_and_add(&machine->held, 1);
	if (wake && !__sync_lock_test_and_set(&machine->news, 1))
		bpf_ringbuf_output(&hf_news, &address, sizeof(address), 0);
	return TCX_DROP;
}

static __always_inline struct connection *connection_of(const struct key *key)
{
	struct connection *known = bpf_map_lookup_elem(&hf_connections, key);

	if (!known) {
		struct connection none = {};

		bpf_map_update_elem(&hf_connections, key, &none, BPF_NOEXIST);
		known = bpf_map_lookup_elem(&hf_connections, key);
	}
	return known;
}

/* Turns the probe in `skb` into the machine's answer and sends it back where it came from. */
static __always_inline int answer(struct __sk_buff *skb, const struct iphdr *ip, __u8 *old, __u32 old_length,
				  __u32 data, const struct hf_connection *connection)
{
	__u8 new[HF_TCP_MAX] = {};
	__u8 turned[2 * ETH_ALEN], ether[2 * ETH_ALEN];
	__u8 ports[4] = {old[2], old[3], old[0], old[1]};
	__u32 stray = 0, length;
	struct hf_segment segment;
	struct iphdr back = {};
	__s64 difference;

	hf_answer(connection, &segment);
	length = hf_write(new, ports, &segment);

	/* The checksum may stand for the whole segment or, left to the card, for the pseudo header alone; the helper
	 * knows which, so it is told what changed and not what it is to be. */
	new[16] = old[16];
	new[17] = old[17];
	if (data && bpf_skb_load_bytes(skb, TCP_AT + old_length, &stray, 1))
		return TCX_DROP;
	difference = bpf_csum_diff((__be32 *)old, HF_TCP_MAX, (__be32 *)new, HF_TCP_MAX, 0);
	difference = bpf_csum_diff(&stray, sizeof(stray), 0, 0, difference);

	back.version = 4;
	back.ihl = 5;
	back.tot_len = bpf_htons(sizeof(back) + length);
	back.frag_off = bpf_htons(0x4000);
	back.ttl = 64;
	back.protocol = IPPROTO_TCP;
	back.saddr = ip->daddr;
	back.daddr = ip->saddr;
	{
		__u64 sum = bpf_csum_diff(0, 0, (__be32 *)&back, sizeof(back), 0);

		sum = (sum & 0xffff) + (sum >> 16);
		sum = (sum & 0xffff) + (sum >> 16);
		back.check = ~sum;
	}

	if (bpf_skb_load_bytes(skb, 0, ether, sizeof(ether)))
		return TCX_DROP;
	__builtin_memcpy(turned, ether + ETH_ALEN, ETH_ALEN);
	__builtin_memcpy(turned + ETH_ALEN, ether, ETH_ALEN);

	if (skb->len != TCP_AT + length && bpf_skb_change_tail(skb, TCP_AT + length, 0))
		return TCX_DROP;
	if (bpf_skb_store_bytes(skb, 0, turned, sizeof(turned), 0) ||
	    bpf_skb_store_bytes(skb, IP_AT, &back, sizeof(back), 0))
		return TCX_DROP;
	if (length == HF_TCP_STAMPED ? bpf_skb_store_bytes(skb, TCP_AT, new, HF_TCP_STAMPED, 0)
				     : bpf_skb_store_bytes(skb, TCP_AT, new, HF_TCP_MIN, 0))
		return TCX_DROP;
	if (bpf_l4_csum_replace(skb, TCP_AT + 16, 0, difference, 0))
		return TCX_DROP;
	if (length != old_length + data &&
	    bpf_l4_csum_replace(skb, TCP_AT + 16, bpf_htons(old_length + data), bpf_htons(length),
				BPF_F_PSEUDO_HDR | sizeof(__u16)))
		return TCX_DROP;
	return bpf_redirect(skb->ifindex, 0);
}

SEC("classifier")
int holdfast_tap(struct __sk_buff *skb)
{
	struct machine *sender, *receiver;
	struct connection *connection;
	__u8 header[HF_TCP_MAX] = {};
	struct hf_segment segment;
	struct iphdr ip;
	struct key key;
	__u32 total, length;

	if (skb->protocol != bpf_htons(ETH_P_IP) || bpf_skb_load_bytes(skb, IP_AT, &ip, sizeof(ip)))
		return TCX_NEXT;
	sender = bpf_map_lookup_elem(&hf_machines, &ip.saddr);
	receiver = bpf_map_lookup_elem(&hf_machines, &ip.daddr);
	if (!sender) {
		/* Kept apart: joined into one test, the two pointers are or-ed, which the verifier refuses. */
		barrier_var(receiver);
		if (!receiver)
			return TCX_NEXT;
	}

	total = bpf_ntohs(ip.tot_len);
	if (ip.protocol != IPPROTO_TCP || ip.ihl != 5 || ip.frag_off & bpf_htons(FRAGMENT) ||
	    total < sizeof(ip) + HF_TCP_MIN || bpf_skb_load_bytes(skb, TCP_AT, header, HF_TCP_MIN))
		goto unread;
	total -= sizeof(ip);
	length = (header[12] >> 4) * 4;
	if (length > HF_TCP_MIN && length <= HF_TCP_MAX) {
		__u32 options = length - HF_TCP_MIN;

		if (options > HF_TCP_MAX - HF_TCP_MIN ||
		    bpf_skb_load_bytes(skb, TCP_AT + HF_TCP_MIN, header + HF_TCP_MIN, options))
			goto unread;
	}
	length = hf_read(header, total, &segment);
	if (!length)
		goto unread;

	if (sender) {
		key.machine = ip.saddr;
		key.peer = ip.daddr;
		__builtin_memcpy(key.machine_port, header, 2);
		__builtin_memcpy(key.peer_port, header + 2, 2);
		if (segment.flags & HF_RST) {
			bpf_map_delete_elem(&hf_connections, &key);
		} else {
			connection = connection_of(&key);
			if (connection) {
				hf_note_machine(&connection->both, &segment);
				if (hf_span(&segment))
					connection->used = bpf_ktime_get_ns();
			}
		}
	}
	if (!receiver)
		return TCX_NEXT;

	key.machine = ip.daddr;
	key.peer = ip.saddr;
	__builtin_memcpy(key.machine_port, header + 2, 2);
	__builtin_memcpy(key.peer_port, header, 2);
	connection = bpf_map_lookup_elem(&hf_connections, &key);
	switch (hf_judge(receiver->guarded, connection ? &connection->both : 0, &segment)) {
	case HF_PASS:
		if (segment.flags & HF_RST) {
			bpf_map_delete_elem(&hf_connections, &key);
			return TCX_NEXT;
		}
		connection = connection_of(&key);
		if (connection) {
			hf_note_peer(&connection->both, &segment);
			if (hf_span(&segment))
				connection->used = bpf_ktime_get_ns();
		}
		return TCX_NEXT;
	case HF_ANSWER:
		if (!connection)
			return TCX_DROP;
		__sync_fetch_and_add(&receiver->answered, 1);
		return answer(skb, &ip, header, length, segment.length, &connection->both);
	case HF_HOLD_WAKE:
		return hold(receiver, ip.daddr, 1);
	default:
		return hold(receiver, ip.daddr, 0);
	}

unread:
	/* A machine that sleeps gets none of it, and none of it leaves the host. TCP that cannot be read, a fragment say,
	 * may be news; anything but TCP is not for Holdfast to wake for. */
	if (receiver && receiver->guarded)
		return hold(receiver, ip.daddr, ip.protocol == IPPROTO_TCP);
	return TCX_NEXT;
}

char LICENSE[] SEC("license") = "GPL";
