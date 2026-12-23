// Lays both runs on one clock and that clock on an axis, with the first request after the sleep drawn closer: it is over
// in a fraction of a second, after half a minute in which little happens.

const ROUND = [0.01, 0.02, 0.05, 0.1, 0.2, 0.5, 1, 2, 5, 10, 20, 50, 100, 200, 500];
const unitFor = (span, squares) => ROUND.find((unit) => span / unit <= squares) ?? ROUND.at(-1);

const COARSE_SQUARES = 60;
const FINE_SQUARES = 24;
const NARROW = 640;

const NANOSECOND = 1e-9;

const SLOWER = [1, 2, 5, 10, 20, 30, 50, 100];
const CLOSE_UP_SECONDS = 14;

export const timelineOf = ({ alone, kept }) => {
  const legs = [alone, kept];
  const toShared = (leg, at) => at - leg.sleptAt;
  // There and back the last digit may get lost, and with it what happens at that very moment.
  const toLeg = (leg, time) => time + leg.sleptAt + NANOSECOND;
  const from = Math.floor(Math.min(...legs.map((leg) => toShared(leg, 0))));
  const to = Math.ceil(Math.max(...legs.map((leg) => toShared(leg, leg.end))));

  const coarse = unitFor(to - from, COARSE_SQUARES);
  const times = legs
    .flatMap((leg) =>
      [
        ...leg.acts.flatMap(({ at, back }) => [at, back]),
        ...leg.requests.flatMap(({ askedAt, answeredAt, failedAt }) => [askedAt, answeredAt, failedAt]),
        ...leg.phases.slice(1).map((phase) => phase.from),
      ]
        .filter((at) => at !== null)
        .map((at) => toShared(leg, at)),
    )
    .sort((one, other) => one - other);

  const asked = Math.min(...legs.map((leg) => toShared(leg, leg.first.askedAt)));
  const settled = Math.max(...legs.map((leg) => toShared(leg, leg.first.answeredAt ?? leg.first.failedAt)));
  const fine = unitFor(settled - asked, FINE_SQUARES - 5);
  // Its edge would hide what happens right on it.
  const last = times.reduce((edge, time) => (time > edge && time - edge < 3 * fine ? time : edge), settled);
  const close = { from: (Math.floor(asked / fine) - 1) * fine, to: (Math.ceil(last / fine) + 1) * fine };

  // Nobody can tell two apart that are closer than a fiftieth of a square: the later one shows both.
  const apart = (time) => (time >= close.from && time < close.to ? fine : coarse) / 50;
  const beats = times.filter((time, index) => !(times[index + 1] - time <= apart(time)));

  const slower = SLOWER.findLast((factor) => factor * (close.to - close.from) <= CLOSE_UP_SECONDS) ?? 1;
  return { from, to, close, beats, slower, toShared, toLeg };
};

export const beatAfter = ({ beats, to }, time) => beats.find((beat) => beat > time) ?? to;
export const beatBefore = ({ beats, from }, time) => beats.findLast((beat) => beat < time) ?? from;
export const beatAt = ({ beats, from }, time) => beats.findLast((beat) => beat <= time) ?? from;

/** How many recorded seconds pass in one of playing. */
export const paceAt = ({ close, slower }, time) => (time >= close.from && time < close.to ? 1 / slower : 1);

/** The time `played` seconds of playing after `time`. */
export const advance = (timeline, time, played) => {
  const edge = [timeline.close.from, timeline.close.to].find((one) => time < one) ?? timeline.to;
  const pace = paceAt(timeline, time);
  const left = (edge - time) / pace;
  if (played < left) return time + played * pace;
  return edge === timeline.to ? edge : advance(timeline, edge, played - left);
};

/** The axis at this width. All its squares are of one size; what one is worth differs between the sections. */
export const scaleOf = ({ from, to, close }, width) => {
  const coarse = unitFor(to - from, COARSE_SQUARES);
  const fine = unitFor(close.to - close.from, width < NARROW ? 2 * FINE_SQUARES : FINE_SQUARES);
  const parts = [
    { from, to: close.from, unit: coarse, close: false },
    { from: close.from, to: close.to, unit: fine, close: true },
    { from: close.to, to, unit: coarse, close: false },
  ];
  const squares = parts.map((part) => (part.to - part.from) / part.unit);
  const square = width / squares.reduce((sum, count) => sum + count, 0);
  const sections = parts.map((part, index) => ({
    ...part,
    x: squares.slice(0, index).reduce((sum, count) => sum + count, 0) * square,
    width: squares[index] * square,
  }));
  // The parts of the axis need not add up to all of it, but its end is where playing begins anew.
  const toX = (time) => {
    if (time >= to) return width;
    const section = sections.findLast((one) => one.from <= time) ?? sections[0];
    return Math.min(width, Math.max(0, section.x + ((time - section.from) / section.unit) * square));
  };
  const toTime = (x) => {
    if (x >= width) return to;
    const section = sections.findLast((one) => one.x <= x) ?? sections[0];
    return Math.min(to, Math.max(from, section.from + ((x - section.x) / square) * section.unit));
  };
  return { sections, square, width, toX, toTime };
};
