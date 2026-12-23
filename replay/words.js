// What the page says of a run at a time. The drawing and the lines above it use the same words.

export const PROBE = 'are you there?';

const times = (count) => (count === 1 ? 'once' : `${count} times`);
const seconds = (span, digits) => `${span.toFixed(digits)} s`;

const clientSays = ({ kind, request, again }) => {
  if (kind === 'opening') return 'connects';
  if (kind === 'probe') return PROBE;
  if (kind === 'goodbye') return 'gives up';
  return `request ${request}${again ? ', sent again' : ''}`;
};

const answers = ({ kind, request, reset }) => {
  if (reset) return 'reset';
  if (kind === 'probe') return 'yes';
  return kind === 'request' ? `answer ${request}` : 'accepts';
};

const replyTo = (act, returned, holdfast) => {
  const { kind, fate, by, back } = act;
  if (fate === 'unsent') return [null, 'never sent'];
  if (returned) return [by, answers(act)];
  if (kind === 'goodbye') return [null, ''];
  if (fate === 'delivered') return ['machine', 'has it'];
  if (fate === 'answered') return ['host', 'has it'];
  if (fate === 'left') return ['outside', back === null ? 'no answer' : 'no answer yet'];
  if (!holdfast) return [null, 'goes nowhere'];
  return ['host', kind === 'probe' ? 'keeps it' : 'holds it, wakes the machine'];
};

/** What the client said last, and who gave it what for that. */
export const dialogueOf = (leg, { act, returned }, at) => {
  if (at < 0) return { client: '', by: null, reply: '' };
  if (!act) return { client: 'not connected yet', by: null, reply: '' };
  const [by, reply] = replyTo(act, returned, leg.holdfast);
  return { client: clientSays(act), by, reply };
};

/** What the packets of the last exchange show, beyond what each of them says. */
export const verdictOf = ({ taps, packets, holdfast }, { act, returned }, at) => {
  if (!act) return '';
  if (act.fate === 'unsent') {
    const last = packets.findLast((packet) => packet.at <= at);
    return `Nothing went out. The last packet was ${seconds(act.at - last.at, 1)} before.`;
  }
  if (act.fate === 'answered') return 'None of it is on the machine’s tap: the host answered.';
  if (act.fate === 'held') return `Seen once, and nowhere after that${holdfast ? ': the host held it' : ''}.`;
  if (act.fate !== 'left') return '';
  const { device } = act.packets.find((packet) => packet.device !== taps.client && packet.device !== taps.machine);
  const reset = returned && act.reset && act.by !== 'machine' ? ' The reset did not come in from the machine.' : '';
  return `It went on to ${device}, which is neither’s tap: it is on its way out of the host.${reset}`;
};

export const machineOf = ({ machine, since }, at) =>
  machine === 'asleep' ? `asleep for ${seconds(at - since, 1)}` : machine;

export const nameOf = ({ holdfast }) => (holdfast ? 'With Holdfast' : 'Without Holdfast');

/** What came of each run, and whether that is bad. */
export const resultsOf = ({ alone, kept }) =>
  [
    ['requests answered', ({ answered, asked }) => ({ text: `${answered} of ${asked}`, bad: answered < asked })],
    ['resets the client got', ({ resets }) => ({ text: String(resets), bad: resets > 0 })],
    ['its one connection', ({ ended }) => ({ text: ended === null ? 'kept' : 'lost', bad: ended !== null })],
    [
      'first answer after the sleep',
      ({ first_answer: took }) => ({ text: took === null ? 'never' : seconds(took, 2), bad: took === null }),
    ],
  ].map(([what, of]) => [what, of(alone.outcome), of(kept.outcome)]);

export const headlineOf = ({ alone, kept }) => {
  const { id } = kept.first;
  const asleep = Math.min(...[alone, kept].map(({ first, sleptAt }) => first.askedAt - sleptAt));
  // A number stays on the line of what it counts.
  return (
    `${kept.outcome.asked} requests on one TCP connection. ` +
    `The machine sleeps after request\u00a0${id - 1}; request\u00a0${id} comes ${Math.round(asleep)}\u00a0s later.`
  );
};

/** The whole run in a few sentences, for those who do not see the drawing. */
export const summaryOf = (leg) => {
  const count = (wanted) => leg.acts.filter(wanted).length;
  const probes = (by) => count((act) => act.kind === 'probe' && act.by === by && !act.reset);
  const left = count(({ fate }) => fate === 'left');
  const byMachine = leg.acts.some(({ reset, by }) => reset && by === 'machine');
  const { asked, answered, resets } = leg.outcome;
  const held = leg.acts.find(({ kind, fate }) => kind === 'request' && fate === 'held')?.request;
  const again = leg.acts.some(({ request, by }) => held !== undefined && request === held && by === 'machine');
  return [
    `${nameOf(leg)}: ${answered} of ${asked} requests answered.`,
    probes('machine') > 0 && `“${PROBE}” was answered ${times(probes('machine'))} by the machine.`,
    probes('host') > 0 && `While the machine was not awake it was answered ${times(probes('host'))} by the host.`,
    held && `Request ${held} was held at the host${again ? ', and answered by the machine when it was sent again' : ''}.`,
    left > 0 && `What the client sent was on its way out of the host ${times(left)}.`,
    resets > 0 && `The client got a reset ${times(resets)}${byMachine ? '' : ', not from the machine'}.`,
  ]
    .filter(Boolean)
    .join(' ');
};

export const whenOf = (recorded) => `${new Date(recorded * 1000).toISOString().slice(0, 16).replace('T', ' ')} UTC`;

/** `rate` recorded seconds pass in one of playing. */
export const paceOf = (rate) => {
  if (rate === 1) return 'real time';
  const factor = Number((rate > 1 ? rate : 1 / rate).toFixed(1));
  return rate > 1 ? `${factor}× real time` : `${factor}× slower than real time`;
};

/** The time on the clock both runs share. */
export const clockOf = (time, digits) => `${time < 0 ? '−' : '+'}${Math.abs(time).toFixed(digits)} s`;

const CONNECTION = { none: 'not connected', open: 'connection open', lost: 'connection lost' };

export const connectionOf = ({ connection }, at) => (at < 0 ? 'not started yet' : CONNECTION[connection]);

/** All that is shown at a time, for those who hear it. */
export const spokenOf = (time, runs) => {
  const upper = (text) => text[0].toUpperCase() + text.slice(1);
  const told = runs.flatMap(({ leg, state, at }) => {
    if (at < 0) return [`${nameOf(leg)}: ${connectionOf(state, at)}.`];
    const { client, by, reply } = dialogueOf(leg, state, at);
    const answer = by ? `${upper(by)}: ${reply}` : reply && upper(reply);
    const said = state.act ? [`Client: ${client}`, answer].filter(Boolean) : [];
    return [
      `${nameOf(leg)}: machine ${state.machine}, ${connectionOf(state, at)}.`,
      ...said.map((one) => (one.endsWith('?') ? one : `${one}.`)),
    ];
  });
  const when = `${Math.abs(time).toFixed(1)} seconds ${time < 0 ? 'before' : 'after'} the machine was hibernated.`;
  return [when, ...told].join(' ');
};
