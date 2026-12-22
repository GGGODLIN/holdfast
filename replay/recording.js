// Reads what `holdfast demo --record` wrote and works out what happened to each packet. Nothing here knows the page.

export class RecordingError extends Error {
  name = 'RecordingError';
}

const refuse = (why) => {
  throw new RecordingError(why);
};

const isObject = (value) => typeof value === 'object' && value !== null && !Array.isArray(value);
const isText = (value) => typeof value === 'string' && value !== '';

const OBJECT = ['an object', isObject];
const LIST = ['a list with something in it', (value) => Array.isArray(value) && value.length > 0];
const TEXT = ['a text', isText];
const FLAG = ['true or false', (value) => typeof value === 'boolean'];
const NUMBER = ['a number', Number.isFinite];
const COUNT = ['a count', (value) => Number.isSafeInteger(value) && value >= 0];
const orNull = ([kind, is]) => [`${kind} or null`, (value) => value === null || is(value)];

const RECORDING = { recorded: COUNT, holdfast: TEXT, virtax: TEXT, kernel: TEXT, architecture: TEXT, legs: LIST };
const LEG = { holdfast: FLAG, machine: TEXT, client: TEXT, server: TEXT, outcome: OBJECT, moments: LIST, packets: LIST };
const OUTCOME = { asked: COUNT, answered: COUNT, resets: COUNT, ended: orNull(TEXT), first_answer: orNull(NUMBER) };
const MOMENT = { at: NUMBER, who: TEXT, what: TEXT };
const PACKET = { at: NUMBER, device: TEXT, out: FLAG, from: TEXT, to: TEXT, flags: TEXT, length: COUNT };

const check = (value, shape, path) => {
  if (!isObject(value)) refuse(`${path || 'the file'} is not an object`);
  for (const [key, [kind, is]] of Object.entries(shape)) {
    const place = `the field ${path ? `${path}.` : ''}${key}`;
    if (!Object.hasOwn(value, key)) refuse(`${place} is missing`);
    if (!is(value[key])) refuse(`${place} is not ${kind}`);
  }
};

const SAYINGS = {
  client: {
    opened: /^opened its connection$/,
    asks: /^sends request (?<request>\d+)$/,
    answered: /^has the answer to request (?<request>\d+) after [\d.]+ s$/,
    unanswered: /^has no answer to request (?<request>\d+) after \d+ s$/,
    lost: /^lost its connection: (?<why>.+)$/,
    cannot: /^cannot send request (?<request>\d+): (?<why>.+)$/,
  },
  cluster: { hibernated: /^the machine is hibernated$/, running: /^the machine is running$/ },
  demo: { hibernates: /^hibernates the machine$/, wakes: /^wakes the machine by hand$/ },
};

const momentOf = ({ at, who, what }, path) => {
  for (const [kind, saying] of Object.entries(SAYINGS[who] ?? {})) {
    const said = saying.exec(what);
    if (said) return { at, kind, request: Number(said.groups?.request ?? 0), why: said.groups?.why ?? null };
  }
  return refuse(`${path}.what is nothing this page knows of`);
};

const requestsOf = (moments, path) => {
  const requests = [];
  const known = (id) => requests.find((one) => one.id === id) ?? refuse(`${path} have an answer to no request`);
  for (const { at, kind, request } of moments) {
    if (kind === 'asks') requests.push({ id: request, askedAt: at, answeredAt: null, failedAt: null });
    if (kind === 'cannot') requests.push({ id: request, askedAt: at, answeredAt: null, failedAt: at });
    if (kind === 'answered') known(request).answeredAt = at;
    if (kind === 'unanswered') known(request).failedAt = at;
    if (kind === 'lost' && requests.at(-1)?.answeredAt === null) requests.at(-1).failedAt ??= at;
  }
  if (requests.some(({ id }, index) => id !== index + 1)) refuse(`${path} do not count the requests one by one`);
  if (requests.some((one) => one.answeredAt === null && one.failedAt === null)) refuse(`${path} leave a request open`);
  return requests;
};

// The host passes a packet on within a millisecond, and TCP waits 200 before it sends one again.
const CROSSING = 0.1;
// Packets and moments are stamped by two clocks.
const CLOCKS = 0.02;

const tapsOf = (packets, isClients, path) => {
  const opening = (byClient) =>
    packets.find((packet) => isClients(packet) === byClient && packet.flags.includes('S') && !packet.out)?.device;
  const [client, machine] = [opening(true), opening(false)];
  if (!client || !machine) refuse(`${path} do not show the connection opening`);
  return { client, machine };
};

/** Each packet once, with every sighting of it. One that never came in from its sender was made on the way. */
const tripsOf = (packets, isClients, enters) => {
  const trips = [];
  for (const packet of packets) {
    const { at, device, out, flags, length } = packet;
    const byClient = isClients(packet);
    const entered = enters(packet);
    const known = entered
      ? null
      : trips.findLast(
          (trip) =>
            trip.byClient === byClient &&
            trip.flags === flags &&
            trip.length === length &&
            at - trip.at < CROSSING &&
            !trip.packets.some((seen) => seen.device === device && seen.out === out),
        );
    if (known) known.packets.push(packet);
    else trips.push({ at, byClient, entered, flags, length, packets: [packet] });
  }
  return trips;
};

const fateOf = (trip, taps) => {
  if (trip.packets.some(({ device, out }) => out && device === taps.machine)) return 'delivered';
  return trip.packets.some(({ device }) => device !== taps.client && device !== taps.machine) ? 'left' : 'held';
};

// The shortest request is a digit and a line's end; a keepalive probe carries nothing, or one byte sent before.
const kindOf = ({ flags, length }, owed) => {
  if (flags.includes('S')) return 'opening';
  if (/[RF]/.test(flags)) return 'goodbye';
  if (length > 1) return 'request';
  // With nothing to acknowledge, a bare packet can only ask whether the other side is there.
  return owed ? 'acknowledgement' : 'probe';
};

// A bare acknowledgement answers a probe and nothing else, and it is all the host ever sends.
const settles = ({ kind }, { flags, length }) => {
  if (kind === 'opening') return flags.includes('S');
  return kind === 'probe' || length > 0 || flags.includes('R');
};

/** What the client sent, one after the other, each with what became of it and what came back. */
const actsOf = (trips, taps, requests, path) => {
  const acts = [];
  let owed = false;
  for (const trip of trips) {
    const kind = trip.byClient ? kindOf(trip, owed) : null;
    if (trip.byClient) owed = false;
    if (trip.byClient && kind !== 'acknowledgement') {
      const request = kind === 'request' ? requests.findLast(({ askedAt }) => askedAt <= trip.at + CLOCKS)?.id : null;
      if (request === undefined) refuse(`${path} carry a request before the client made one`);
      acts.push({
        kind,
        at: trip.at,
        fate: fateOf(trip, taps),
        by: null,
        back: null,
        reset: false,
        request,
        again: request !== null && acts.some((act) => act.request === request),
        packets: [...trip.packets],
      });
      continue;
    }
    const act = acts.at(-1) ?? refuse(`${path} do not begin with the client`);
    act.packets.push(...trip.packets);
    if (trip.byClient) continue;
    const arrived = trip.packets.find(({ device, out }) => out && device === taps.client);
    if (arrived) owed ||= trip.length > 0 || /[SF]/.test(trip.flags);
    if (act.back !== null || !settles(act, trip)) continue;
    const reset = trip.flags.includes('R');
    // The machine answers what it got and nothing else, and a reset the host does not send.
    if (trip.entered !== (act.fate === 'delivered') || (reset && act.fate === 'held')) {
      refuse(`${path} do not agree on where a packet went`);
    }
    if (!arrived) continue;
    if (act.fate === 'held') act.fate = 'answered';
    act.by = trip.entered ? 'machine' : act.fate === 'answered' ? 'host' : 'outside';
    act.back = arrived.at;
    act.reset = reset;
  }
  return acts;
};

const unsentOf = (requests, acts) =>
  requests
    .filter(({ id, failedAt }) => failedAt !== null && !acts.some(({ request }) => request === id))
    .map(({ id, failedAt }) => ({
      kind: 'request',
      at: failedAt,
      fate: 'unsent',
      by: null,
      back: null,
      reset: false,
      request: id,
      again: false,
      packets: [],
    }));

const NEXT = {
  awake: { hibernates: 'falling asleep', guarded: 'falling asleep', news: 'falling asleep', hibernated: 'asleep' },
  'falling asleep': { hibernated: 'asleep', running: 'awake' },
  asleep: { wakes: 'waking', news: 'waking', running: 'awake' },
  waking: { running: 'awake' },
};

/** Where the machine was. The cluster tells of `hibernated` and `running` only: the rest begins with its first sign. */
const phasesOf = (moments, acts, holdfast) => {
  const kept = holdfast ? acts.filter(({ fate }) => fate === 'answered' || fate === 'held') : [];
  const signs = [
    ...moments.map(({ at, kind }) => ({ at, sign: kind })),
    ...kept.map(({ at, kind }) => ({ at, sign: kind === 'probe' ? 'guarded' : 'news' })),
  ].sort((one, other) => one.at - other.at);
  const phases = [{ state: 'awake', from: 0 }];
  for (const { at, sign } of signs) {
    const state = NEXT[phases.at(-1).state][sign];
    if (state) phases.push({ state, from: at });
  }
  return phases;
};

const legOf = (raw, path) => {
  check(raw, LEG, path);
  check(raw.outcome, OUTCOME, `${path}.outcome`);
  raw.moments.forEach((moment, index) => check(moment, MOMENT, `${path}.moments[${index}]`));
  raw.packets.forEach((packet, index) => check(packet, PACKET, `${path}.packets[${index}]`));

  const { holdfast, client, server, outcome } = raw;
  const moments = raw.moments.map((moment, index) => momentOf(moment, `${path}.moments[${index}]`));
  const ends = new Set(raw.packets.map(({ from, to }) => [from, to].sort().join(' ')));
  const between = [...ends][0].split(' ');
  const isOf = (address) => between.some((end) => end.startsWith(`${address}.`));
  if (ends.size !== 1 || !isOf(client) || !isOf(server)) {
    refuse(`${path}.packets are not those of one connection between the client and the server`);
  }

  const isClients = ({ from }) => from.startsWith(`${client}.`);
  const taps = tapsOf(raw.packets, isClients, `${path}.packets`);
  const enters = (packet) => !packet.out && packet.device === (isClients(packet) ? taps.client : taps.machine);
  // What the host sends on at once is seen twice at the same moment. It came in from its sender first.
  const packets = raw.packets.toSorted((one, other) => one.at - other.at || enters(other) - enters(one));
  const requests = requestsOf(moments, `${path}.moments`);
  const sent = actsOf(tripsOf(packets, isClients, enters), taps, requests, `${path}.packets`);
  const acts = [...sent, ...unsentOf(requests, sent)].sort((one, other) => one.at - other.at);
  const phases = phasesOf(moments, acts, holdfast);
  // Asked for, accepted, and the last step seen at both ends too.
  const confirmed = ({ packets: seen }) =>
    [taps.client, taps.machine].every((tap) =>
      seen.some((packet) => packet.device === tap && isClients(packet) && !packet.flags.includes('S')),
    );
  const openedAt =
    acts.find((act) => act.kind === 'opening' && act.back !== null && confirmed(act))?.back ??
    refuse(`${path}.packets do not show the connection opening`);
  const sleptAt = moments.find(({ kind }) => kind === 'hibernated')?.at ?? refuse(`${path}.moments have no sleep`);
  const first = requests.find(({ askedAt }) => askedAt > sleptAt) ?? refuse(`${path}.moments end with the sleep`);
  const lost = moments.find(({ kind }) => kind === 'lost');
  const lostAt = Math.min(
    lost?.at ?? Infinity,
    ...acts.filter(({ reset }) => reset).map(({ back }) => back),
    ...acts.filter(({ kind }) => kind === 'goodbye').map(({ at }) => at),
  );

  const agree = (field, agrees) => agrees || refuse(`${path}.outcome.${field} is not what the rest of the run shows`);
  const took = first.answeredAt === null ? null : first.answeredAt - first.askedAt;
  agree('asked', outcome.asked === requests.length);
  agree('answered', outcome.answered === requests.filter(({ answeredAt }) => answeredAt !== null).length);
  agree('resets', outcome.resets === packets.filter((one) => one.out && one.flags.includes('R') && !isClients(one)).length);
  agree('ended', outcome.ended === (lost?.why ?? null) && (outcome.ended === null) === (lostAt === Infinity));
  agree(
    'first_answer',
    took === null || outcome.first_answer === null
      ? took === outcome.first_answer
      : Math.abs(took - outcome.first_answer) < CLOCKS,
  );
  for (const { id, answeredAt } of requests) {
    const seen = acts.some(({ request, by }) => request === id && by === 'machine');
    if (answeredAt !== null && !seen) refuse(`${path}.packets lack an answer the client has`);
  }

  return {
    holdfast,
    machine: raw.machine,
    client,
    server,
    outcome,
    packets,
    taps,
    requests,
    acts,
    phases,
    first,
    openedAt,
    lostAt,
    sleptAt,
    byHand: moments.some(({ kind }) => kind === 'hibernates'),
    end: Math.max(moments.at(-1).at, packets.at(-1).at),
  };
};

/**
 * Both runs of the recording, and where and when it was made.
 *
 * @throws {RecordingError} when any of it is missing, malformed, or at odds with the rest: half a recording would show
 * results nobody measured.
 */
export const parseRecording = (text) => {
  const raw = (() => {
    try {
      return JSON.parse(text);
    } catch {
      return refuse('the file is not JSON');
    }
  })();
  check(raw, RECORDING, '');
  const legs = raw.legs.map((leg, index) => legOf(leg, `legs[${index}]`));
  const alone = legs.find(({ holdfast }) => !holdfast);
  const kept = legs.find(({ holdfast }) => holdfast);
  if (legs.length !== 2 || !alone || !kept) refuse('legs are not one run without Holdfast and one with it');
  if (alone.requests.length !== kept.requests.length || alone.first.id !== kept.first.id) {
    refuse('legs are not the same conversation twice');
  }
  const { recorded, holdfast, virtax, kernel, architecture } = raw;
  return { recorded, holdfast, virtax, kernel, architecture, alone, kept };
};

const statusAt = ({ askedAt, answeredAt, failedAt }, at) => {
  if (answeredAt !== null && answeredAt <= at) return 'answered';
  if (failedAt !== null && failedAt <= at) return 'failed';
  return askedAt <= at ? 'asked' : 'to come';
};

/** How it stood `at` seconds after the run began. */
export const stateAt = (leg, at) => {
  const phase = leg.phases.findLast(({ from }) => from <= at) ?? leg.phases[0];
  const act = leg.acts.findLast((one) => one.at <= at) ?? null;
  const requests = leg.requests.map((request) => statusAt(request, at));
  const opened = leg.openedAt <= at ? 'open' : 'none';
  return {
    machine: phase.state,
    since: phase.from,
    connection: leg.lostAt <= at ? 'lost' : opened,
    act,
    returned: act !== null && act.back !== null && act.back <= at,
    requests,
    answered: requests.filter((status) => status === 'answered').length,
  };
};
