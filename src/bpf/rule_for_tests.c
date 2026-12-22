/* SPDX-License-Identifier: Apache-2.0 OR GPL-2.0 */
/* The rule of `rule.h` as functions the tests can call. */
#include "rule.h"

int hf_test_judge(int guarded, const struct hf_connection *connection, const struct hf_segment *segment)
{
	return hf_judge(guarded, connection, segment);
}

void hf_test_note_machine(struct hf_connection *connection, const struct hf_segment *segment)
{
	hf_note_machine(connection, segment);
}

void hf_test_note_peer(struct hf_connection *connection, const struct hf_segment *segment)
{
	hf_note_peer(connection, segment);
}

void hf_test_answer(const struct hf_connection *connection, struct hf_segment *answer)
{
	hf_answer(connection, answer);
}

__u32 hf_test_read(const __u8 *header, __u32 total, struct hf_segment *segment)
{
	return hf_read(header, total, segment);
}

__u32 hf_test_write(__u8 *header, const __u8 *ports, const struct hf_segment *segment)
{
	return hf_write(header, ports, segment);
}
