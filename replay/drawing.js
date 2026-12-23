// Draws a run as the ways its packets took between client, host and machine. Everything stands where it was in time;
// only a way back that would fall on the way there is set off a little.

import { PROBE } from './words.js';

const SPACE = 'http://www.w3.org/2000/svg';

const tidy = (value) => (typeof value === 'number' ? Number(value.toFixed(2)) : value);

const draw = (name, attributes = {}, ...children) => {
  const element = document.createElementNS(SPACE, name);
  for (const [key, value] of Object.entries(attributes)) element.setAttribute(key, tidy(value));
  element.append(...children);
  return element;
};

const path = (texts, ...values) => String.raw({ raw: texts }, ...values.map(tidy));
const cross = (x, y) => path`M${x - 4} ${y - 4}l8 8m0 -8l-8 8`;
const tipDown = (x, y) => path`M${x - 3.5} ${y - 5}L${x} ${y}L${x + 3.5} ${y - 5}`;
const tipUp = (x, y) => path`M${x - 3.5} ${y + 5}L${x} ${y}L${x + 3.5} ${y + 5}`;

// In squares from the top, so that the tracks lie on the grid.
const ROW = { words: 0.68, client: 1, reply: 2.3, host: 3, wakes: 4.65, machine: 5, took: 6.5, left: 6.72, outside: 7, end: 7.5 };

// How many units make a square one can see, and how many lie between two labels.
const squareOf = ({ square }) => [1, 2, 5, 10].find((units) => square * units >= 13) ?? 10;
const labelOf = ({ square }) => [5, 10, 20, 50, 100].find((units) => square * units >= 36) ?? 100;

const linesOf = (scale) => {
  const [units, label] = [squareOf(scale), labelOf(scale)];
  return scale.sections.flatMap(({ from, to, unit, x }) => {
    const first = Math.ceil(from / (unit * units) - 1e-6);
    const last = Math.floor(to / (unit * units) + 1e-6);
    const digits = Math.max(0, Math.ceil(-Math.log10(unit * label) - 1e-6));
    return Array.from({ length: last - first + 1 }, (_, index) => {
      const count = (first + index) * units;
      return {
        x: x + (count - from / unit) * scale.square,
        labelled: count % label === 0,
        text: (count * unit).toFixed(digits).replace('-', '−'),
      };
    });
  });
};

const gridOf = (scale, side, height) => {
  const close = scale.sections.find((section) => section.close);
  // It begins below the words, which may run on across it.
  const broken = (x) => path`M${x} ${side * ROW.client}V${side * (ROW.machine + 1.5) - 8}l-6 5l12 6l-6 5V${height}`;
  return draw(
    'g',
    { class: 'grid' },
    draw('rect', { class: 'sheet-wide', width: scale.width, height }),
    draw('rect', { class: 'sheet-close', x: close.x, width: close.width, height }),
    ...Array.from({ length: Math.floor(height / side) + 1 }, (_, row) =>
      draw('path', { d: path`M0 ${row * side}H${scale.width}` }),
    ),
    ...linesOf(scale).map(({ x, labelled }) =>
      draw('path', { class: labelled ? 'heavy' : '', d: path`M${x} 0V${height}` }),
    ),
    draw('path', { class: 'break', d: broken(close.x) + broken(close.x + close.width) }),
  );
};

/** What an act looks like: its way there and back, what stands at their ends, and whose doing it was. */
const shapeOf = (act, { x, back: returns, room, holdfast }, y) => {
  const client = y(ROW.client);
  if (act.fate === 'unsent') return { tone: 'lost', back: x, there: cross(x, client), tips: '' };
  if (act.fate === 'held') {
    const stop = y(ROW.host);
    const tone = holdfast ? 'host' : 'lost';
    return { tone, back: x, there: path`M${x} ${client}V${stop}`, tips: path`M${x - 6} ${stop}h12` };
  }
  const [tone, bottom] = {
    delivered: ['', y(ROW.machine)],
    answered: ['host', y(ROW.host)],
    left: ['lost', y(ROW.outside)],
  }[act.fate];
  const there = path`M${x} ${client}V${bottom}`;
  if (returns === null) return { tone, back: x, there, tips: tipDown(x, bottom) };

  const turn = Math.min(Math.max(4, y(0.3)), 0.62 * room);
  const back = Math.max(returns, x + turn);
  const bend = act.fate === 'left' ? 0 : Math.min((back - x) / 2, 5);
  const home = path`V${bottom - bend}Q${x} ${bottom} ${x + bend} ${bottom}H${back - bend}Q${back} ${bottom} ${back} ${bottom - bend}V${client}`;
  const ends = [
    act.fate === 'left' && tipDown(x, bottom),
    act.reset ? cross(back, client) : turn > 5 && tipUp(back, client),
  ];
  return {
    tone: act.reset ? 'lost' : tone,
    back,
    there,
    // What went out and what came back for it are two packets that did not meet at one place.
    whole: act.fate === 'left' ? there + path`M${back} ${bottom}V${client}` : path`M${x} ${client}` + home,
    home: path`M${back} ${bottom}V${client}`,
    route: path`M${x} ${client}` + home,
    atOnce: returns < x + turn,
    tips: ends.filter(Boolean).join(''),
  };
};

/** Requests close to each other share their words, unless some were sent and others not. */
const runsOf = (shapes) =>
  shapes.reduce((runs, shape) => {
    const last = runs.at(-1)?.at(-1);
    const joins =
      last?.act.kind === 'request' &&
      shape.act.kind === 'request' &&
      !shape.act.again &&
      !last.act.again &&
      shape.x - last.x < 24 &&
      (shape.act.fate === 'unsent') === (last.act.fate === 'unsent');
    return joins ? [...runs.slice(0, -1), [...runs.at(-1), shape]] : [...runs, [shape]];
  }, []);

/** The words over a run of acts, and the shorter ones for where those do not fit. */
const wordsOf = (run) => {
  const [first, last] = [run[0].act, run.at(-1).act];
  if (first.kind === 'probe') return [PROBE, '?'];
  if (first.kind === 'goodbye') return ['gives up'];
  if (first.kind === 'opening') return [];
  if (first.again) return [`request ${first.request}, sent again`, 'again'];
  if (first === last) return [`request ${first.request}`, `${first.request}`];
  return [`requests ${first.request}–${last.request}`, `${first.request}–${last.request}`];
};

const word = (text, x, y, tone = '', anchor = 'start') =>
  draw('text', { x, y, class: `word ${tone}`, 'text-anchor': anchor }, text);

/** What the client says, over the line of its connection. */
const saidOf = (shapes, { y, limit, measure }) => {
  const probes = shapes.filter(({ act }) => act.kind === 'probe');
  // Said in full by some and not by others it would look as if they differed.
  const dense = probes.some(({ x }, index) => index > 0 && x - probes[index - 1].x < measure(PROBE) + 5);
  const runs = runsOf(shapes)
    .map((run) => ({ first: run[0], probe: run[0].act.kind === 'probe', words: wordsOf(run) }))
    .map((run) => (run.probe && dense ? { ...run, words: run.words.slice(-1) } : run))
    .filter(({ words }) => words.length > 0);
  // A request's words begin where it does. A probe's stand over it, or are moved on by those before them, as long as
  // they still reach over it.
  const beginOf = ({ first, probe }, text) => (probe ? (first.x + first.back - measure(text)) / 2 : first.x - 1);
  const { said } = runs.reduce(
    (before, one, index) => {
      const next = runs[index + 1];
      const until = next ? beginOf(next, next.words.at(-1)) : limit;
      const places = one.words.map((text) => {
        const [wanted, width] = [beginOf(one, text), measure(text)];
        const begin = one.probe ? Math.max(wanted, before.until) : wanted;
        const fits = begin >= before.until && begin <= Math.max(wanted, one.first.x) && begin + width <= until;
        return { text, begin, end: begin + width, fits };
      });
      const place = places.find(({ fits }) => fits);
      if (!place) return before;
      const lost = one.first.act.fate === 'unsent' || one.first.act.fate === 'left';
      return {
        said: [...before.said, word(place.text, place.begin, y(ROW.words), lost ? 'lost' : '')],
        until: place.end + 5,
      };
    },
    { said: [], until: 0 },
  );
  return said;
};

const actOf = (leg, { act, x, back, room, tone, there, whole, tips }, { y, side, measure }) => {
  const inside = (row) => y(row + 0.5) + side * 0.2;
  const beside = (text, from, row, colour) =>
    from + measure(text) <= x + room ? [word(text, from, row, colour)] : [];
  const wakes = leg.holdfast && act.fate === 'held' && act.kind === 'request';
  return draw(
    'g',
    { class: `act ${tone}` },
    draw('path', { d: whole ?? there }),
    draw('path', { class: 'tip', d: tips }),
    ...(wakes ? [draw('path', { class: 'wakes', d: path`M${x} ${y(ROW.host + 1)}V${y(ROW.machine)}` })] : []),
    ...(wakes ? [draw('path', { class: 'tip', d: tipDown(x, y(ROW.machine)) })] : []),
    ...(wakes ? beside('wakes it', x + 6, y(ROW.wakes), 'host') : []),
    ...(act.fate === 'held' && leg.holdfast ? beside('held', x + 5, inside(ROW.host), 'on-dark') : []),
    ...(act.fate === 'left' ? beside('on its way out', back + 5, y(ROW.left), 'lost') : []),
    ...(act.back !== null && act.kind === 'probe' && !act.reset ? beside('yes', back + 4, y(ROW.reply), tone) : []),
    ...(act.back !== null && act.again && !act.reset ? beside('answer', back + 5, y(ROW.reply), tone) : []),
    ...(act.reset ? beside('reset', back + 5, y(ROW.reply), 'lost') : []),
    ...(act.reset && act.back === leg.lostAt
      ? beside('connection lost', back + 9, y(ROW.client) + side * 0.2, 'lost')
      : []),
  );
};

/** The machine as far as it runs, and the host where it stands in for it. */
const barsOf = (leg, shapes, { xOf, y, side, measure }) => {
  const inside = (row) => y(row + 0.5) + side * 0.2;
  // Only what left the host goes through where the machine would be.
  const through = shapes.filter(({ act }) => act.fate === 'left').map(({ x, back }) => [x - 4, back + 4]);
  const clear = (text, x, width) =>
    [x + 7, ...through.map(([, to]) => to + 3)].find((from) => {
      const to = from + measure(text);
      return from >= x + 7 && to <= x + width - 5 && !through.some(([start, end]) => start < to && end > from);
    });
  return leg.phases.flatMap(({ state, from }, index) => {
    const until = leg.phases[index + 1]?.from ?? leg.end;
    const [x, width] = [xOf(from), xOf(until) - xOf(from)];
    const texts = { awake: ['awake'], asleep: [`asleep, ${(until - from).toFixed(1)} s`, 'asleep'] }[state] ?? [];
    const text = texts.find((one) => clear(one, x, width) !== undefined);
    const guards = leg.holdfast && state !== 'awake';
    const guarding = state === 'asleep' && ['answers for the machine', 'answers'].find((one) => measure(one) <= width - 12);
    return [
      draw('rect', { class: 'bar', 'data-state': state, x, y: y(ROW.machine), width, height: side }),
      ...(text ? [word(text, clear(text, x, width), inside(ROW.machine), state === 'awake' ? 'on-dark' : '')] : []),
      ...(guards ? [draw('rect', { class: 'guard', x, y: y(ROW.host), width, height: side })] : []),
      ...(guards && guarding ? [word(guarding, x + 7, inside(ROW.host), 'on-dark')] : []),
    ];
  });
};

/** How long the first request after the sleep took, as one writes a length into a drawing. */
const tookOf = ({ first: { askedAt, answeredAt } }, { xOf, y, side, measure }) => {
  if (answeredAt === null) return [];
  const [from, to, row] = [xOf(askedAt), xOf(answeredAt), y(ROW.took)];
  const text = `${(answeredAt - askedAt).toFixed(2)} s`;
  const half = measure(text) / 2 + 5;
  const middle = (from + to) / 2;
  if (middle - half < from + 8) return [];
  return [
    draw('path', { class: 'took', d: path`M${from} ${row - 5}v10M${middle - half} ${row}H${from}m5 -3l-5 3l5 3` }),
    draw('path', { class: 'took', d: path`M${to} ${row - 5}v10M${middle + half} ${row}H${to}m-5 -3l5 3l-5 3` }),
    word(text, middle, row + side * 0.2, '', 'middle'),
  ];
};

const marksOf = (leg, shapes, place) => {
  const { xOf, y, side, measure } = place;
  const [begins, ends] = [xOf(0), xOf(leg.end)];
  const origin = 'begins here, hibernated by hand';
  return [
    draw('path', { class: 'outside', d: path`M${begins} ${y(ROW.outside)}H${ends}` }),
    draw('rect', { class: 'band', x: begins, y: y(ROW.host), width: ends - begins, height: side }),
    ...barsOf(leg, shapes, place),
    draw('path', {
      class: 'connection',
      d: path`M${xOf(leg.openedAt)} ${y(ROW.client)}H${xOf(Math.min(leg.lostAt, leg.end))}`,
    }),
    ...shapes.map((shape) => actOf(leg, shape, place)),
    ...saidOf(shapes, place),
    ...tookOf(leg, place),
    ...(leg.byHand && measure(origin) < begins - 12
      ? [word(origin, begins - 8, y(ROW.client) + side * 0.2, 'soft', 'end')]
      : []),
  ];
};

const measureIn = (svg, size) => {
  const context = document.createElement('canvas').getContext('2d');
  const { fontFamily, fontWeight } = getComputedStyle(svg);
  context.font = `${fontWeight} ${size}px ${fontFamily}`;
  return (text) => context.measureText(text).width;
};

const TRACKS = [
  ['client', ROW.client],
  ['host', ROW.host + 0.5],
  ['machine', ROW.machine + 0.5],
  ['outside', ROW.outside],
];

/** Draws the run and gives back what moves the time on it. */
export const drawStrip = (svg, leg, { timeline, scale, gutter, margin }) => {
  const side = scale.square * squareOf(scale);
  const y = (row) => row * side;
  const height = y(ROW.end);
  const size = Math.min(16, Math.max(10.5, side * 0.6));
  svg.style.fontSize = `${size}px`;
  svg.setAttribute('viewBox', path`0 0 ${gutter + scale.width} ${height}`);
  svg.setAttribute('height', tidy(height));

  const xOf = (at) => scale.toX(timeline.toShared(leg, at));
  const limit = scale.width + Math.min(margin - 2, side);
  const place = { xOf, y, side, limit, measure: measureIn(svg, size) };
  const shapes = leg.acts.map((act, index) => {
    const x = xOf(act.at);
    const next = leg.acts[index + 1];
    const where = { x, back: act.back === null ? null : xOf(act.back), room: (next ? xOf(next.at) : limit) - x };
    return { act, ...where, ...shapeOf(act, { ...where, holdfast: leg.holdfast }, y) };
  });

  const [past, turning] = [`${svg.id}-past`, `${svg.id}-turning`];
  const inked = draw('rect', { x: -10, y: -10, width: 0, height: height + 20 });
  const playhead = draw('path', { class: 'playhead', d: path`M0 0V${height}` });
  const packet = draw('g', { class: 'packet' });
  svg.replaceChildren(
    draw(
      'defs',
      {},
      draw('clipPath', { id: past }, inked),
      draw(
        'pattern',
        { id: turning, width: 5, height: 5, patternUnits: 'userSpaceOnUse', patternTransform: 'rotate(45)' },
        draw('path', { class: 'hatch', d: 'M1 0V5' }),
      ),
    ),
    ...TRACKS.map(([name, row]) => word(name, gutter - 9, y(row) + size * 0.34, 'soft', 'end')),
    draw(
      'g',
      { transform: `translate(${gutter} 0)`, style: `--turning: url(#${turning})` },
      gridOf(scale, side, height),
      draw('g', { class: 'to-come' }, ...marksOf(leg, shapes, place)),
      draw('g', { 'clip-path': `url(#${past})` }, ...marksOf(leg, shapes, place)),
      packet,
      playhead,
    ),
  );

  let shown;
  return (time, { act, returned }) => {
    const x = scale.toX(time);
    // With nothing left to come, words may run on past the edge.
    inked.setAttribute('width', tidy(x < scale.width ? x + 10 : x + 200));
    playhead.setAttribute('transform', `translate(${tidy(x)} 0)`);

    const shape = shapes[leg.acts.indexOf(act)];
    const home = returned && !shape?.atOnce;
    const now = shape && `${act.at}${home}`;
    if (now === shown) return;
    const first = shown === undefined;
    shown = now;
    if (first || !shape || act.fate === 'unsent') {
      packet.replaceChildren();
      return;
    }
    const route = draw('path', { class: shape.tone, d: home ? shape.home : shape.atOnce ? shape.route : shape.there });
    packet.replaceChildren(route);
    route.style.setProperty('--length', String(Math.ceil(route.getTotalLength())));
  };
};

/** The labels under both runs: the time, and what a square is worth. */
export const drawAxis = (svg, { scale, gutter }) => {
  const units = squareOf(scale);
  const size = Math.min(15, Math.max(12, scale.square * units * 0.55));
  const box = Math.round(size * 0.75);
  const height = Math.ceil(size * 2.9);
  svg.style.fontSize = `${size}px`;
  const measure = measureIn(svg, size);
  const [wide, close] = scale.sections;
  const worth = ({ unit }) => (unit * units < 1 ? `${Math.round(unit * units * 1000)} ms` : `${unit * units} s`);
  const legend = (section, more) => {
    const texts = [`a square is ${worth(section)}${more}`, worth(section)];
    const text = texts.find((one) => measure(one) + box + 8 < section.width) ?? texts[1];
    return [
      draw('rect', { class: 'square', x: section.x + 0.5, y: height - box - 1.5, width: box, height: box }),
      word(text, section.x + box + 6, height - 2, 'soft'),
    ];
  };
  svg.setAttribute('viewBox', path`0 0 ${gutter + scale.width} ${height}`);
  svg.setAttribute('height', String(height));
  svg.replaceChildren(
    draw(
      'g',
      { transform: `translate(${gutter} 0)` },
      ...linesOf(scale)
        .filter(({ labelled }) => labelled)
        .flatMap(({ x, text }) => [draw('path', { d: path`M${x} 0v4` }), word(text, x, size * 1.3, '', 'middle')]),
      ...legend(wide, '; 0 is when the machine was hibernated'),
      ...legend(close, `: drawn ${Math.round(wide.unit / close.unit)} times wider`),
    ),
  );
};
