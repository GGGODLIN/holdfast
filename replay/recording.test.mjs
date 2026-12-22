import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';

import { parseRecording, RecordingError, stateAt } from './recording.js';

const CLIENT = '10.0.0.3';
const MACHINE = '10.0.0.2';

const sighting = (at, device, out, byClient, flags, length) => ({
  at,
  device,
  out,
  from: byClient ? `${CLIENT}.40000` : `${MACHINE}.9000`,
  to: byClient ? `${MACHINE}.9000` : `${CLIENT}.40000`,
  flags,
  length,
});

// One packet, as each device on its way has it.
const toMachine = (at, flags, length = 0) => [
  sighting(at, 'tap-client', false, true, flags, length),
  sighting(at + 0.0001, 'tap-machine', true, true, flags, length),
];
const toClient = (at, flags, length = 0) => [
  sighting(at, 'tap-machine', false, false, flags, length),
  sighting(at + 0.0001, 'tap-client', true, false, flags, length),
];
const stops = (at, flags, length = 0) => [sighting(at, 'tap-client', false, true, flags, length)];
const appears = (at, flags, length = 0) => [sighting(at, 'tap-client', true, false, flags, length)];
const leaves = (at, flags, length = 0) => [
  sighting(at, 'tap-client', false, true, flags, length),
  sighting(at, 'way-out', false, true, flags, length),
];

const opening = () => [...toMachine(1, 'S'), ...toClient(1.001, 'S.'), ...toMachine(1.002, '.')];
const talk = (at) => [...toMachine(at, 'P.', 2), ...toClient(at + 0.001, 'P.', 2), ...toMachine(at + 0.002, '.')];
const client = (at, what) => ({ at, who: 'client', what });
const cluster = (at, what) => ({ at, who: 'cluster', what });
const demo = (at, what) => ({ at, who: 'demo', what });

const alone = (changes = {}) => ({
  holdfast: false,
  machine: 'mch_a',
  client: CLIENT,
  server: MACHINE,
  outcome: { asked: 3, answered: 1, resets: 1, ended: 'Connection reset by peer', first_answer: null },
  moments: [
    client(1.01, 'opened its connection'),
    client(2, 'sends request 1'),
    client(2.01, 'has the answer to request 1 after 0.01 s'),
    demo(2.5, 'hibernates the machine'),
    cluster(3, 'the machine is hibernated'),
    client(13, 'sends request 2'),
    client(13.0001, 'lost its connection: Connection reset by peer'),
    demo(13.2, 'wakes the machine by hand'),
    cluster(13.4, 'the machine is running'),
    client(13.41, 'cannot send request 3: Connection reset by peer'),
  ],
  packets: [...opening(), ...talk(2.005), ...leaves(6, '.'), ...appears(6.001, 'R')],
  ...changes,
});

const kept = (changes = {}) => ({
  holdfast: true,
  machine: 'mch_b',
  client: CLIENT,
  server: MACHINE,
  outcome: { asked: 3, answered: 3, resets: 0, ended: null, first_answer: 0.31 },
  moments: [
    client(1.01, 'opened its connection'),
    client(2, 'sends request 1'),
    client(2.01, 'has the answer to request 1 after 0.01 s'),
    cluster(9, 'the machine is hibernated'),
    client(19, 'sends request 2'),
    cluster(19.2, 'the machine is running'),
    client(19.31, 'has the answer to request 2 after 0.31 s'),
    client(19.5, 'sends request 3'),
    client(19.51, 'has the answer to request 3 after 0.01 s'),
  ],
  packets: [
    ...opening(),
    ...talk(2.005),
    ...toMachine(5, '.'), ...toClient(5.001, '.'),
    ...stops(8, '.'), ...appears(8.0001, '.'),
    ...stops(11, '.'), ...appears(11.0001, '.'),
    ...stops(14, '.'), ...appears(14.0001, '.'),
    ...stops(19.005, 'P.', 2),
    ...toMachine(19.21, 'P.', 2), ...toClient(19.25, '.'), ...toClient(19.3, 'P.', 2), ...toMachine(19.302, '.'),
    ...talk(19.505),
  ],
  ...changes,
});

const recording = (...legs) => ({
  recorded: 1797968075,
  holdfast: '0.1.0',
  virtax: 'b987270b0e13a273',
  kernel: '6.17.0',
  architecture: 'x86_64',
  legs: legs.length ? legs : [alone(), kept()],
});

const read = (what) => parseRecording(JSON.stringify(what));
const shipped = readFileSync(new URL('./recording.json', import.meta.url), 'utf8');
const acts = (leg, kind) => leg.acts.filter((act) => act.kind === kind);

test('a probe is answered by the machine while it is awake, by the host while it is not', () => {
  const probes = acts(read(recording()).kept, 'probe');
  assert.deepEqual(probes.map(({ at, fate, by }) => ({ at, fate, by })), [
    { at: 5, fate: 'delivered', by: 'machine' },
    { at: 8, fate: 'answered', by: 'host' },
    { at: 11, fate: 'answered', by: 'host' },
    { at: 14, fate: 'answered', by: 'host' },
  ]);
  assert.deepEqual(probes.map(({ back }) => back), [5.0011, 8.0001, 11.0001, 14.0001]);
});

test('what the machine said last before it slept is not taken for what the host answers', () => {
  const lost = sighting(7.5, 'tap-machine', false, false, '.', 0);
  const packets = [...kept().packets, lost].sort((one, other) => one.at - other.at);
  const probe = read(recording(alone(), kept({ packets }))).kept.acts.find(({ at }) => at === 8);
  assert.deepEqual([probe.fate, probe.by, probe.back], ['answered', 'host', 8.0001]);
});

test('a request the sleeping machine is kept from is held, and reaches it when it is sent again', () => {
  const requests = acts(read(recording()).kept, 'request');
  assert.deepEqual(requests.map(({ request, fate, again, by }) => ({ request, fate, again, by })), [
    { request: 1, fate: 'delivered', again: false, by: 'machine' },
    { request: 2, fate: 'held', again: false, by: null },
    { request: 2, fate: 'delivered', again: true, by: 'machine' },
    { request: 3, fate: 'delivered', again: false, by: 'machine' },
  ]);
  // A bare acknowledgement comes first; the answer is what carries something.
  assert.equal(requests[2].back, 19.3001);
});

test('what reaches a device that is neither one\'s tap left the host, and its reset is not the machine\'s', () => {
  const [probe] = acts(read(recording()).alone, 'probe');
  assert.deepEqual(
    { at: probe.at, fate: probe.fate, by: probe.by, back: probe.back, reset: probe.reset },
    { at: 6, fate: 'left', by: 'outside', back: 6.001, reset: true },
  );
});

test('what leaves the host may get nothing back at all', () => {
  const dropped = alone({
    outcome: { asked: 3, answered: 1, resets: 0, ended: 'Connection timed out', first_answer: null },
    moments: alone().moments.map((moment) => ({ ...moment, what: moment.what.replace('reset by peer', 'timed out') })),
    packets: [...opening(), ...talk(2.005), ...leaves(6, '.'), ...leaves(9, '.'), ...leaves(12, 'R.')],
  });
  const leg = read(recording(dropped, kept())).alone;
  assert.deepEqual(acts(leg, 'probe').map(({ fate, by, back }) => ({ fate, by, back })), [
    { fate: 'left', by: null, back: null },
    { fate: 'left', by: null, back: null },
  ]);
  assert.deepEqual(acts(leg, 'goodbye').map(({ at, fate }) => ({ at, fate })), [{ at: 12, fate: 'left' }]);
  assert.equal(stateAt(leg, 11).connection, 'open');
  assert.equal(stateAt(leg, 12).connection, 'lost');
});

test('a machine that is hibernated alone need not lose its connection', () => {
  const lucky = alone({
    outcome: { asked: 3, answered: 3, resets: 0, ended: null, first_answer: 0.01 },
    moments: [
      ...alone().moments.slice(0, 5),
      demo(12, 'wakes the machine by hand'),
      cluster(12.3, 'the machine is running'),
      client(13, 'sends request 2'),
      client(13.01, 'has the answer to request 2 after 0.01 s'),
      client(13.5, 'sends request 3'),
      client(13.51, 'has the answer to request 3 after 0.01 s'),
    ],
    packets: [...opening(), ...talk(2.005), ...talk(13.005), ...talk(13.505)],
  });
  const state = stateAt(read(recording(lucky, kept())).alone, 14);
  assert.deepEqual([state.connection, state.answered], ['open', 3]);
});

test('an acknowledgement of what just came is no probe, and a probe may carry one old byte', () => {
  const packets = [...opening(), ...talk(2.005), ...toMachine(5, '.', 1), ...toClient(5.001, '.')];
  const leg = read(recording(alone(), kept({ packets: [...packets, ...kept().packets.slice(16)] }))).kept;
  assert.deepEqual(leg.acts.slice(0, 3).map(({ kind, at }) => [kind, at]), [['opening', 1], ['request', 2.005], ['probe', 5]]);
});

test('a request that never reached the wire is unsent', () => {
  const leg = read(recording()).alone;
  assert.deepEqual(acts(leg, 'request').filter(({ fate }) => fate === 'unsent').map(({ request, at }) => [request, at]), [
    [2, 13.0001],
    [3, 13.41],
  ]);
});

test('the machine is where the cluster says, and falls asleep and wakes from the first sign of it', () => {
  const { alone: without, kept: holdfast } = read(recording());
  assert.deepEqual(without.phases, [
    { state: 'awake', from: 0 },
    { state: 'falling asleep', from: 2.5 },
    { state: 'asleep', from: 3 },
    { state: 'waking', from: 13.2 },
    { state: 'awake', from: 13.4 },
  ]);
  assert.deepEqual(holdfast.phases, [
    { state: 'awake', from: 0 },
    { state: 'falling asleep', from: 8 },
    { state: 'asleep', from: 9 },
    { state: 'waking', from: 19.005 },
    { state: 'awake', from: 19.2 },
  ]);
});

test('each time has its state', () => {
  const legs = read(recording());
  const at = (name, time) => {
    const { machine, connection, answered, act, returned } = stateAt(legs[name], time);
    return [machine, connection, answered, act && [act.kind, act.at, act.fate, returned]];
  };
  const expected = [
    ['kept', 0, ['awake', 'none', 0, null]],
    ['kept', 1.5, ['awake', 'open', 0, ['opening', 1, 'delivered', true]]],
    ['kept', 5.5, ['awake', 'open', 1, ['probe', 5, 'delivered', true]]],
    ['kept', 8.5, ['falling asleep', 'open', 1, ['probe', 8, 'answered', true]]],
    ['kept', 10, ['asleep', 'open', 1, ['probe', 8, 'answered', true]]],
    ['kept', 12, ['asleep', 'open', 1, ['probe', 11, 'answered', true]]],
    ['kept', 19.1, ['waking', 'open', 1, ['request', 19.005, 'held', false]]],
    ['kept', 19.22, ['awake', 'open', 1, ['request', 19.21, 'delivered', false]]],
    ['kept', 19.305, ['awake', 'open', 1, ['request', 19.21, 'delivered', true]]],
    ['kept', 19.4, ['awake', 'open', 2, ['request', 19.21, 'delivered', true]]],
    ['kept', 99, ['awake', 'open', 3, ['request', 19.505, 'delivered', true]]],
    ['alone', 2.7, ['falling asleep', 'open', 1, ['request', 2.005, 'delivered', true]]],
    ['alone', 6.0005, ['asleep', 'open', 1, ['probe', 6, 'left', false]]],
    ['alone', 7, ['asleep', 'lost', 1, ['probe', 6, 'left', true]]],
    ['alone', 13.1, ['asleep', 'lost', 1, ['request', 13.0001, 'unsent', false]]],
    ['alone', 13.3, ['waking', 'lost', 1, ['request', 13.0001, 'unsent', false]]],
    ['alone', 13.5, ['awake', 'lost', 1, ['request', 13.41, 'unsent', false]]],
  ];
  assert.deepEqual(expected.map(([name, time]) => [name, time, at(name, time)]), expected);
  assert.deepEqual(stateAt(legs.kept, 19.1).requests, ['answered', 'asked', 'to come']);
  assert.deepEqual(stateAt(legs.alone, 13.1).requests, ['answered', 'failed', 'to come']);
});

test('the shipped recording is read, and its packets bear its outcome out', () => {
  const { alone: without, kept: holdfast } = parseRecording(shipped);
  for (const leg of [without, holdfast]) {
    const told = leg.acts.flatMap((act) => act.packets);
    assert.equal(told.length, leg.packets.length);
    assert.equal(new Set(told).size, leg.packets.length);
    const last = stateAt(leg, leg.end);
    assert.equal(last.answered, leg.outcome.answered);
    assert.equal(last.connection, leg.outcome.ended === null ? 'open' : 'lost');
  }
  const asleep = holdfast.acts.filter(({ at }) => !['awake'].includes(stateAt(holdfast, at).machine));
  assert.ok(asleep.length > 1);
  assert.deepEqual([...new Set(asleep.map(({ fate }) => fate))].sort(), ['answered', 'held']);
});

const appended = (leg, ...more) => ({ ...leg, packets: [...leg.packets, ...more.flat()].sort((one, other) => one.at - other.at) });
const missing = (leg, at, device) => ({
  ...leg,
  packets: leg.packets.filter((one) => one.device !== device || Math.abs(one.at - at) > 1e-6),
});

test('in which order sightings of the same moment are written down changes nothing', () => {
  const backwards = (whole) => ({ ...whole, legs: whole.legs.map((leg) => ({ ...leg, packets: leg.packets.toReversed() })) });
  assert.deepEqual(read(backwards(recording())), read(recording()));
  assert.deepEqual(read(backwards(JSON.parse(shipped))), parseRecording(shipped));
});

test('what the host sends after it held a request is not the answer to it, and the machine wakes', () => {
  const leg = read(recording(alone(), appended(kept(), appears(19.0052, '.')))).kept;
  const held = leg.acts.find(({ at }) => at === 19.005);
  assert.deepEqual([held.fate, held.by, held.back], ['held', null, null]);
  assert.deepEqual(leg.phases.at(-2), { state: 'waking', from: 19.005 });
});

test('a connection whose first try got lost is open from when the next was accepted', () => {
  const leg = read(recording(appended(alone(), stops(0.2, 'S')), kept())).alone;
  assert.deepEqual([0.5, 1.5].map((at) => stateAt(leg, at).connection), ['none', 'open']);
});

const places = (value, path = []) =>
  value === null || typeof value !== 'object'
    ? [path]
    : [...(path.length ? [path] : []), ...Object.keys(value).flatMap((key) => places(value[key], [...path, key]))];

const changed = (whole, path, change) => {
  const copy = structuredClone(whole);
  const holder = path.slice(0, -1).reduce((value, key) => value[key], copy);
  change(holder, path.at(-1));
  return copy;
};

const refusal = (what) => {
  try {
    read(what);
  } catch (error) {
    assert.ok(error instanceof RecordingError, String(error));
    return error.message;
  }
  return null;
};

test('a recording with any field missing is refused, by the field\'s name', () => {
  const whole = recording();
  const fields = places(whole).filter((path) => !/^\d+$/.test(path.at(-1)));
  assert.ok(fields.length > 300);
  for (const path of fields) {
    const why = refusal(changed(whole, path, (holder, key) => delete holder[key]));
    assert.ok(why?.endsWith(`${path.at(-1)} is missing`), `${path.join('.')}: ${why}`);
  }
});

test('a recording with a value of another kind is refused', () => {
  const whole = recording();
  const other = (value) => (typeof value === 'number' ? String(value) : 7);
  for (const path of places(whole)) {
    const why = refusal(changed(whole, path, (holder, key) => {
      holder[key] = other(holder[key]);
    }));
    assert.ok(why, path.join('.'));
  }
});

test('what is no recording is refused', () => {
  for (const text of ['', '<!doctype html>', '{"legs":', 'null', '[]', '7', '{}']) {
    assert.throws(() => parseRecording(text), RecordingError, text);
  }
  assert.throws(() => parseRecording(shipped.slice(0, -2)), RecordingError);
});

test('a recording that contradicts itself is refused, without its numbers', () => {
  const outcome = (changes) => recording(alone(), kept({ outcome: { ...kept().outcome, ...changes } }));
  const cases = {
    'more answers than the client got': outcome({ answered: 2 }),
    'more requests than were made': outcome({ asked: 4 }),
    'a reset that is not on the wire': outcome({ resets: 1 }),
    'an end nobody saw': outcome({ ended: 'Connection reset by peer' }),
    'another first answer': outcome({ first_answer: 0.11 }),
    'no first answer though there is one': outcome({ first_answer: null }),
  };
  for (const [what, contradictory] of Object.entries(cases)) {
    const why = refusal(contradictory);
    assert.match(why ?? '', /outcome\.\w+/, what);
    assert.doesNotMatch(why.replace(/\[\d\]/, ''), /\d/, what);
  }
});

test('two runs that cannot be laid side by side are refused', () => {
  const without = (leg, what) => ({ ...leg, moments: leg.moments.filter((moment) => moment.what !== what) });
  const cases = {
    'one leg': recording(alone()),
    'three legs': recording(alone(), kept(), kept()),
    'the same leg twice': recording(kept(), kept()),
    'a machine that never slept': recording(alone(), without(kept(), 'the machine is hibernated')),
    'a moment nobody knows': recording(alone(), kept({ moments: [...kept().moments, client(20, 'sings')] })),
    'a state nobody knows': recording(alone(), kept({ moments: [...kept().moments, cluster(20, 'the machine is on fire')] })),
    'packets of others': recording(alone(), kept({ client: '10.0.0.9' })),
    'packets of two connections': recording(
      alone(),
      kept({ packets: kept().packets.map((one, index) => (index < 2 ? { ...one, from: `${CLIENT}.39999` } : one)) }),
    ),
    'a request without an end': recording(
      alone(),
      kept({ outcome: { ...kept().outcome, answered: 2 }, moments: kept().moments.slice(0, -1) }),
    ),
    'an answer that is not on the wire': recording(alone(), kept({ packets: kept().packets.slice(0, -6) })),
    'packets without the opening': recording(alone(), kept({ packets: kept().packets.slice(6) })),
    'a request in one that is not in the other': recording(
      alone({ outcome: { ...alone().outcome, asked: 2 }, moments: alone().moments.slice(0, -1) }),
      kept(),
    ),
  };
  for (const [what, odd] of Object.entries(cases)) assert.ok(refusal(odd), what);
});

test('packets that contradict each other are refused, not guessed at', () => {
  const cases = {
    'the machine answers a probe that never reached it': [alone(), missing(kept(), 5.0001, 'tap-machine')],
    'the machine answers a request that never reached it': [alone(), missing(kept(), 2.0051, 'tap-machine')],
    'the machine answers what never reached it, and the client does not get it': [
      alone(),
      missing(missing(kept(), 5.0001, 'tap-machine'), 5.0011, 'tap-client'),
    ],
    'a probe reaches the machine and is answered from nowhere': [alone(), missing(kept(), 5.001, 'tap-machine')],
    'a reset comes back for what never left the host': [missing(alone(), 6, 'way-out'), kept()],
  };
  for (const [what, legs] of Object.entries(cases)) {
    assert.match(refusal(recording(...legs)) ?? 'it is taken', /^legs\[\d\]\.packets do not agree/, what);
  }
});

test('a connection that is not seen to open, step by step at both ends, is refused', () => {
  const steps = ['asks', 'is asked', 'accepts', 'is accepted', 'confirms', 'is confirmed'];
  for (const whole of [recording(), JSON.parse(shipped)]) {
    for (const leg of [0, 1]) {
      steps.forEach((step, gone) => {
        const odd = structuredClone(whole);
        odd.legs[leg].packets.splice(gone, 1);
        assert.match(refusal(odd) ?? 'it is taken', new RegExp(`^legs\\[${leg}\\]\\.packets `), `leg ${leg}: ${step}`);
      });
    }
  }
});

test('with any one sighting lost the page says the same or less, or nothing, but nothing else', () => {
  const whole = parseRecording(shipped);
  // Without its sign a turn is not seen before the cluster tells of it, and an answer that is not seen is none.
  const less = { 'falling asleep': 'awake', waking: 'asleep', answered: 'held' };
  const same = (now, before) => now === before || now === less[before];
  const taken = { alone: 0, kept: 0 };
  for (const [index, name] of ['alone', 'kept'].entries()) {
    whole[name].packets.forEach((packet, gone) => {
      const raw = JSON.parse(shipped);
      raw.legs[index].packets.splice(gone, 1);
      if (refusal(raw) !== null) return;
      taken[name] += 1;
      const leg = read(raw)[name];
      const what = `${name} without packets[${gone}]`;
      for (const act of leg.acts) {
        const before = whole[name].acts.find(({ at }) => Math.abs(at - act.at) < 0.001);
        assert.ok(same(act.fate, before.fate), `${what}: ${act.fate}, not ${before.fate}`);
        assert.ok(act.by === before.by || act.by === null, `${what}: by ${act.by}, not ${before.by}`);
      }
      for (const { from } of [...leg.phases, ...whole[name].phases]) {
        const [now, before] = [leg, whole[name]].map((one) => stateAt(one, from).machine);
        assert.ok(same(now, before), `${what}: ${now} at ${from}, not ${before}`);
      }
    });
  }
  assert.ok(taken.alone > 10 && taken.kept > 30, JSON.stringify(taken));
});
