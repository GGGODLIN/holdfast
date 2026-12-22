/* SPDX-License-Identifier: Apache-2.0 OR GPL-2.0 */
/* The rule for every packet to or from a managed machine. No map, no helper and no clock in here: the packet
 * program and the tests compile this very file. */
#ifndef HOLDFAST_RULE_H
#define HOLDFAST_RULE_H

#include <linux/types.h>

#define HF_INLINE static inline __attribute__((always_inline))

#define HF_FIN 0x01
#define HF_SYN 0x02
#define HF_RST 0x04
#define HF_PSH 0x08
#define HF_ACK 0x10
#define HF_URG 0x20

#define HF_TCP_MIN 20
#define HF_TCP_MAX 60
#define HF_TCP_STAMPED 32

/* What a packet's TCP header says, in the host's byte order. */
struct hf_segment {
	__u32 seq;
	__u32 ack;
	__u32 length; /* of the data */
	__u32 stamp;  /* the timestamp option, when `stamped` */
	__u32 echo;
	__u16 window;
	__u8 flags;
	__u8 stamped;
};

/* What passed on one connection of a managed machine, both ways. */
struct hf_connection {
	__u32 machine_next; /* the sequence number the machine sends next */
	__u32 machine_ack;  /* the last acknowledgement it sent */
	__u32 machine_stamp;
	__u32 machine_echo;
	__u32 peer_next;
	__u32 peer_ack;
	__u16 machine_window;
	__u16 peer_window;
	__u8 machine_seen;
	__u8 peer_seen;
	__u8 stamped;
	__u8 pad;
};

enum hf_verdict {
	HF_PASS = 0,      /* leave it to virtax */
	HF_ANSWER = 1,    /* answer it for the machine */
	HF_HOLD_WAKE = 2, /* keep it from leaving, and wake the machine */
	HF_HOLD = 3,      /* keep it from leaving */
};

/* How much of the sequence space a segment takes. */
HF_INLINE __u32 hf_span(const struct hf_segment *segment)
{
	return segment->length + !!(segment->flags & HF_SYN) + !!(segment->flags & HF_FIN);
}

/* Whether `one` comes after `other`: sequence numbers go round, so it is the shorter way that counts. */
HF_INLINE int hf_after(__u32 one, __u32 other)
{
	return (__s32)(one - other) > 0;
}

HF_INLINE void hf_note_machine(struct hf_connection *connection, const struct hf_segment *segment)
{
	__u32 next = segment->seq + hf_span(segment);
	int first = !connection->machine_seen || segment->flags & HF_SYN;

	/* What it sends again, or its own probe, starts before what it already sent. */
	if (first || hf_after(next, connection->machine_next))
		connection->machine_next = next;
	if (first || hf_after(segment->ack, connection->machine_ack))
		connection->machine_ack = segment->ack;
	connection->machine_window = segment->window;
	connection->machine_stamp = segment->stamp;
	connection->machine_echo = segment->echo;
	connection->stamped = segment->stamped;
	connection->machine_seen = 1;
}

HF_INLINE void hf_note_peer(struct hf_connection *connection, const struct hf_segment *segment)
{
	__u32 next = segment->seq + hf_span(segment);
	int first = !connection->peer_seen || segment->flags & HF_SYN;

	if (first || hf_after(next, connection->peer_next))
		connection->peer_next = next;
	if (first || hf_after(segment->ack, connection->peer_ack))
		connection->peer_ack = segment->ack;
	connection->peer_window = segment->window;
	connection->peer_seen = 1;
}

/* `guarded` once the machine was told to hibernate and until it is seen running again; `connection` is null for
 * one nothing is known of. Only what tells the machine nothing it has not already answered is kept from it: when
 * in doubt, it is woken. */
HF_INLINE enum hf_verdict hf_judge(int guarded, const struct hf_connection *connection,
				   const struct hf_segment *segment)
{
	if (!guarded)
		return HF_PASS;
	if (!connection || !connection->machine_seen || !connection->peer_seen)
		return HF_HOLD_WAKE;
	if ((segment->flags & ~HF_PSH) != HF_ACK)
		return HF_HOLD_WAKE;
	if (hf_after(segment->ack, connection->peer_ack) || segment->window != connection->peer_window)
		return HF_HOLD_WAKE;
	if (hf_after(segment->seq + segment->length, connection->machine_ack))
		return HF_HOLD_WAKE;
	/* A receiver answers whatever starts before what it waits for, and that is how a probe is made. */
	return segment->seq == connection->machine_ack ? HF_HOLD : HF_ANSWER;
}

/* The segment that answers a probe: what the machine itself would send, from what it last sent. */
HF_INLINE void hf_answer(const struct hf_connection *connection, struct hf_segment *answer)
{
	answer->seq = connection->machine_next;
	answer->ack = connection->machine_ack;
	answer->length = 0;
	answer->stamp = connection->machine_stamp;
	answer->echo = connection->machine_echo;
	answer->window = connection->machine_window;
	answer->flags = HF_ACK;
	answer->stamped = connection->stamped;
}

HF_INLINE __u32 hf_get32(const __u8 *at)
{
	return (__u32)at[0] << 24 | (__u32)at[1] << 16 | (__u32)at[2] << 8 | at[3];
}

HF_INLINE void hf_put32(__u8 *at, __u32 value)
{
	at[0] = value >> 24;
	at[1] = value >> 16;
	at[2] = value >> 8;
	at[3] = value;
}

/* Reads a TCP header out of `header`, HF_TCP_MAX bytes with zeros past its end, of a segment that is `total` bytes
 * with its data. Answers its length, or 0 when it is not one. */
HF_INLINE __u32 hf_read(const __u8 *header, __u32 total, struct hf_segment *segment)
{
	__u32 length = (header[12] >> 4) * 4;
	__u32 at = HF_TCP_MIN;
	int step;

	if (length < HF_TCP_MIN || length > total)
		return 0;
	segment->seq = hf_get32(header + 4);
	segment->ack = hf_get32(header + 8);
	segment->flags = header[13] & 0x3f;
	segment->window = (__u16)(header[14] << 8 | header[15]);
	segment->length = total - length;
	segment->stamp = 0;
	segment->echo = 0;
	segment->stamped = 0;
	for (step = 0; step < HF_TCP_MAX - HF_TCP_MIN; step++) {
		__u8 kind;

		if (at >= length || at > HF_TCP_MAX - 10)
			break;
		kind = header[at];
		if (kind == 0)
			break;
		if (kind == 1) {
			at++;
			continue;
		}
		if (kind == 8 && header[at + 1] == 10 && at + 10 <= length) {
			segment->stamp = hf_get32(header + at + 2);
			segment->echo = hf_get32(header + at + 6);
			segment->stamped = 1;
			break;
		}
		if (header[at + 1] < 2)
			break;
		at += header[at + 1];
	}
	return length;
}

/* Writes `segment` as a header into `header`, HF_TCP_MAX zeroed bytes, its checksum left zero. The ports are as they
 * stand on the wire. Answers its length. */
HF_INLINE __u32 hf_write(__u8 *header, const __u8 *ports, const struct hf_segment *segment)
{
	__u32 length = segment->stamped ? HF_TCP_STAMPED : HF_TCP_MIN;

	header[0] = ports[0];
	header[1] = ports[1];
	header[2] = ports[2];
	header[3] = ports[3];
	hf_put32(header + 4, segment->seq);
	hf_put32(header + 8, segment->ack);
	header[12] = length / 4 << 4;
	header[13] = segment->flags;
	header[14] = segment->window >> 8;
	header[15] = segment->window;
	if (segment->stamped) {
		header[20] = 1;
		header[21] = 1;
		header[22] = 8;
		header[23] = 10;
		hf_put32(header + 24, segment->stamp);
		hf_put32(header + 28, segment->echo);
	}
	return length;
}

#endif
