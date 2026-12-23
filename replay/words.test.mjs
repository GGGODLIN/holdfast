import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';

import { parseRecording, stateAt } from './recording.js';
import {
  clockOf,
  dialogueOf,
  headlineOf,
  machineOf,
  paceOf,
  resultsOf,
  spokenOf,
  summaryOf,
  verdictOf,
  whenOf,
} from './words.js';

const raw = JSON.parse(readFileSync(new URL('./recording.json', import.meta.url), 'utf8'));
const recording = parseRecording(JSON.stringify(raw));
const { alone, kept } = recording;
const said = (leg, at) => {
  const { client, by, reply } = dialogueOf(leg, stateAt(leg, at), at);
  return [client, by, reply];
};
const act = (leg, wanted) => leg.acts.find((one) => Object.entries(wanted).every(([key, value]) => one[key] === value));

test('the results are those the recording ends with', () => {
  const expected = raw.legs.map(({ outcome: { asked, answered, resets, ended, first_answer: first } }) => [
    { text: `${answered} of ${asked}`, bad: answered < asked },
    { text: String(resets), bad: resets > 0 },
    { text: ended === null ? 'kept' : 'lost', bad: ended !== null },
    { text: first === null ? 'never' : `${first.toFixed(2)} s`, bad: first === null },
  ]);
  const what = ['requests answered', 'resets the client got', 'its one connection', 'first answer after the sleep'];
  assert.deepEqual(resultsOf(recording), what.map((one, row) => [one, expected[0][row], expected[1][row]]));
  assert.deepEqual(expected.map((results) => results.some(({ bad }) => bad)), [true, false]);
});

test('a probe is answered by whoever answered it', () => {
  const byMachine = act(kept, { kind: 'probe', by: 'machine' });
  const byHost = act(kept, { kind: 'probe', by: 'host' });
  assert.deepEqual(said(kept, byMachine.back), ['are you there?', 'machine', 'yes']);
  assert.deepEqual(said(kept, byHost.back), ['are you there?', 'host', 'yes']);
});

test('what left the host has no answer until a reset comes', () => {
  const left = act(alone, { fate: 'left' });
  assert.deepEqual(said(alone, left.at), ['are you there?', 'outside', 'no answer yet']);
  assert.deepEqual(said(alone, left.back), ['are you there?', 'outside', 'reset']);
});

test('the request that wakes the machine is held, sent again and answered', () => {
  const id = kept.first.id;
  const held = act(kept, { request: id, fate: 'held' });
  const again = act(kept, { request: id, again: true });
  assert.deepEqual(said(kept, held.at), [`request ${id}`, 'host', 'holds it, wakes the machine']);
  assert.deepEqual(said(kept, again.at), [`request ${id}, sent again`, 'machine', 'has it']);
  assert.deepEqual(said(kept, again.back), [`request ${id}, sent again`, 'machine', `answer ${id}`]);
});

test('a request that cannot be sent says so, and nobody answers it', () => {
  const unsent = act(alone, { fate: 'unsent' });
  assert.deepEqual(said(alone, unsent.at), [`request ${unsent.request}`, null, 'never sent']);
});

test('a client that gives up is told nothing, unless somebody answers', () => {
  const goodbye = { ...act(alone, { fate: 'left' }), kind: 'goodbye', back: null, by: null, reset: false };
  const at = goodbye.at;
  const state = { ...stateAt(alone, at), act: goodbye, returned: false };
  assert.deepEqual(dialogueOf(alone, state, at), { client: 'gives up', by: null, reply: '' });
  assert.match(spokenOf(at, [{ leg: alone, state, at }]), /Client: gives up\.$/);
  const answered = { ...state, act: { ...goodbye, back: at, by: 'machine' }, returned: true };
  assert.deepEqual(dialogueOf(alone, answered, at), { client: 'gives up', by: 'machine', reply: 'accepts' });
});

test('before it begins there is nothing to say of a run', () => {
  assert.deepEqual(said(alone, -1), ['', null, '']);
  assert.deepEqual(said(alone, 0), ['not connected yet', null, '']);
});

test('the machine is asleep for as long as it is', () => {
  assert.equal(machineOf(stateAt(kept, 1), 1), 'awake');
  assert.equal(machineOf(stateAt(kept, kept.sleptAt + 12.34), kept.sleptAt + 12.34), 'asleep for 12.3 s');
});

test('the headline and the summary count what is in the recording', () => {
  assert.equal(
    headlineOf(recording).replaceAll('\u00a0', ' '),
    `${raw.legs[1].outcome.asked} requests on one TCP connection. The machine sleeps after request 5; request 6 comes 20 s later.`,
  );
  const probes = kept.acts.filter(({ by, kind }) => by === 'host' && kind === 'probe').length;
  assert.match(summaryOf(kept), new RegExp(`\\b${probes} times by the host`));
  assert.match(summaryOf(kept), /Request 6 was held at the host, and answered by the machine when it was sent again\./);
  assert.match(summaryOf(alone), /a reset once, not from the machine/);
  assert.match(summaryOf(alone), /What the client sent was on its way out of the host once\./);
  assert.doesNotMatch(summaryOf(kept), /reset|out of the host/);
  const own = { ...alone, acts: alone.acts.map((one) => (one.reset ? { ...one, by: 'machine' } : one)) };
  assert.doesNotMatch(summaryOf(own), /not from the machine/);
});

test('when it was made is said in UTC, and how fast it plays against real time', () => {
  assert.equal(whenOf(1797968075), '2026-12-22 19:34 UTC');
  assert.deepEqual([4, 1, 0.5, 1 / 15, 2 / 15].map(paceOf), [
    '4× real time',
    'real time',
    '2× slower than real time',
    '15× slower than real time',
    '7.5× slower than real time',
  ]);
});

test('the verdict on what tcpdump saw is drawn from it', () => {
  const verdict = (leg, wanted) => {
    const one = act(leg, wanted);
    const at = one.back ?? one.at;
    return verdictOf(leg, stateAt(leg, at), at);
  };
  assert.equal(verdict(kept, { by: 'machine', kind: 'probe' }), '');
  assert.equal(verdict(kept, { by: 'host' }), 'None of it is on the machine’s tap: the host answered.');
  assert.equal(verdict(kept, { fate: 'held' }), 'Seen once, and nowhere after that: the host held it.');
  assert.equal(
    verdict(alone, { fate: 'left' }),
    'It went on to virtax-net0, which is neither’s tap: it is on its way out of the host. The reset did not come in from the machine.',
  );
  assert.match(verdict(alone, { fate: 'unsent' }), /^Nothing went out\. The last packet was \d+\.\d s before\.$/);
  assert.equal(verdictOf(kept, stateAt(kept, 0), 0), '');
});

test('the clock counts from the sleep, before it and after it', () => {
  assert.deepEqual([clockOf(-3.456, 2), clockOf(0, 2), clockOf(25.0081, 3)], ['−3.46 s', '+0.00 s', '+25.008 s']);
});

test('what is shown at a time can be said in words', () => {
  const at = (time) => spokenOf(time, [alone, kept].map((leg) => ({ leg, at: time + leg.sleptAt, state: stateAt(leg, time + leg.sleptAt) })));
  assert.equal(
    at(12),
    '12.0 seconds after the machine was hibernated. ' +
      'Without Holdfast: machine asleep, connection lost. Client: are you there? Outside: reset. ' +
      'With Holdfast: machine asleep, connection open. Client: are you there? Host: yes.',
  );
  const before = Math.max(alone.sleptAt, kept.sleptAt) + 0.5;
  assert.equal(
    at(-before),
    `${before.toFixed(1)} seconds before the machine was hibernated. Without Holdfast: not started yet. With Holdfast: not started yet.`,
  );
});
