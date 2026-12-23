import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';

import { parseRecording, stateAt } from './recording.js';
import { advance, beatAfter, beatAt, beatBefore, paceAt, scaleOf, timelineOf } from './timeline.js';

const shipped = readFileSync(new URL('./recording.json', import.meta.url), 'utf8');
const recording = parseRecording(shipped);
const timeline = timelineOf(recording);
const legs = [recording.alone, recording.kept];
const near = (one, other, what) => assert.ok(Math.abs(one - other) < 1e-6, `${what}: ${one} is not ${other}`);

test('both runs lie on one clock that begins when their machine is hibernated', () => {
  for (const leg of legs) {
    near(timeline.toShared(leg, leg.sleptAt), 0, 'the sleep');
    assert.ok(timeline.from <= timeline.toShared(leg, 0));
    assert.ok(timeline.to >= timeline.toShared(leg, leg.end));
    near(timeline.toLeg(leg, timeline.toShared(leg, 12.5)), 12.5, 'there and back');
  }
});

test('the close-up holds the first request after the sleep, whole', () => {
  for (const leg of legs) {
    assert.ok(timeline.close.from < timeline.toShared(leg, leg.first.askedAt));
    assert.ok(timeline.close.to > timeline.toShared(leg, leg.first.answeredAt ?? leg.first.failedAt));
  }
  assert.ok(timeline.close.to - timeline.close.from < (timeline.to - timeline.from) / 20);
});

test('what follows on the heels of that request is not cut off by the edge of the close-up', () => {
  const { alone, kept } = recording;
  const settled = Math.max(...legs.map((leg) => timeline.toShared(leg, leg.first.answeredAt ?? leg.first.failedAt)));
  for (const squares of [1, 2, 2.9]) {
    const follows = settled + squares * scaleOf(timeline, 1296).sections[1].unit;
    const more = timelineOf({ alone, kept: { ...kept, acts: [...kept.acts, { at: follows + kept.sleptAt, back: null }] } });
    assert.ok(more.beats.some((beat) => Math.abs(beat - follows) < 1e-6), `${squares} squares later nothing is seen`);
    const { unit } = scaleOf(more, 1296).sections[1];
    assert.ok(follows <= more.close.to - unit, `${follows} is on the edge ${more.close.to}`);
  }
});

test('a place on the axis and its time are the same thing at any width', () => {
  for (const width of [280, 366, 1296, 1744]) {
    const scale = scaleOf(timeline, width);
    near(scale.toX(timeline.from), 0, 'the beginning');
    near(scale.toX(timeline.to), width, 'the end');
    let before = -1;
    for (let step = 0; step <= 1000; step += 1) {
      const time = timeline.from + ((timeline.to - timeline.from) * step) / 1000;
      const x = scale.toX(time);
      assert.ok(x > before, `${time} at ${width}`);
      near(scale.toTime(x), time, `${time} at ${width}`);
      before = x;
    }
    assert.equal(scale.toTime(-5), timeline.from);
    assert.equal(scale.toTime(width + 5), timeline.to);
  }
});

test('a square is worth a round time, the same in all of a section', () => {
  for (const width of [280, 366, 1296, 1744]) {
    const { sections, square } = scaleOf(timeline, width);
    assert.deepEqual(sections.map(({ close }) => close), [false, true, false]);
    for (const { from, to, unit, x, width: wide } of sections) near(wide, ((to - from) / unit) * square, `${from} at ${width}`);
    near(sections.reduce((sum, section) => sum + section.width, 0), width, 'the whole');
    assert.ok(sections[1].width > width * 0.2, `the close-up is a sliver at ${width}`);
    assert.ok(sections[1].unit * 10 < sections[0].unit);
  }
});

test('every beat is something that happened, and no two look the same', () => {
  const happened = legs.flatMap((leg) =>
    [
      ...leg.acts.flatMap(({ at, back }) => [at, back]),
      ...leg.requests.flatMap(({ askedAt, answeredAt, failedAt }) => [askedAt, answeredAt, failedAt]),
      ...leg.phases.slice(1).map(({ from }) => from),
    ]
      .filter((at) => at !== null)
      .map((at) => timeline.toShared(leg, at)),
  );
  const scale = scaleOf(timeline, 1296);
  for (const beat of timeline.beats) assert.ok(happened.includes(beat), String(beat));
  timeline.beats.slice(1).forEach((beat, index) => {
    assert.ok(scale.toX(beat) - scale.toX(timeline.beats[index]) > 0.4, `${beat} is where the one before it is`);
  });
  for (const at of happened) assert.ok(timeline.beats.some((beat) => beat >= at && scale.toX(beat) - scale.toX(at) < 2), String(at));
});

test('one steps from beat to beat, and stays at either end', () => {
  const { beats, from, to } = timeline;
  assert.equal(beatAfter(timeline, from), beats[0]);
  assert.equal(beatAfter(timeline, beats[3]), beats[4]);
  assert.equal(beatAfter(timeline, beats.at(-1)), to);
  assert.equal(beatAfter(timeline, to), to);
  assert.equal(beatBefore(timeline, to), beats.at(-1));
  assert.equal(beatBefore(timeline, beats[4]), beats[3]);
  assert.equal(beatBefore(timeline, beats[0]), from);
  assert.equal(beatBefore(timeline, from), from);
  assert.equal(beatAt(timeline, (beats[3] + beats[4]) / 2), beats[3]);
  assert.equal(beatAt(timeline, from), from);
});

test('the close-up plays slower, everything else in real time', () => {
  const { close, from, to } = timeline;
  for (const time of [from, 0, close.from - 0.001, close.to, to]) assert.equal(paceAt(timeline, time), 1);
  const pace = paceAt(timeline, (close.from + close.to) / 2);
  const seconds = (close.to - close.from) / pace;
  assert.ok(seconds > 6 && seconds < 20, `${seconds} s`);
});

test('playing skips nothing, however long a frame takes', () => {
  const { close, from, to } = timeline;
  const inClose = (close.to - close.from) / paceAt(timeline, close.from);
  const whole = close.from - from + inClose + (to - close.to);
  near(advance(timeline, from, close.from - from + inClose / 2), (close.from + close.to) / 2, 'half through the close-up');
  near(advance(timeline, close.from - 0.5, 0.5 + inClose + 0.5), close.to + 0.5, 'over the close-up');
  assert.equal(advance(timeline, from, whole + 1), to);
  assert.equal(advance(timeline, to, 1), to);
  let time = from;
  for (let frame = 0; frame < 1000; frame += 1) time = advance(timeline, time, whole / 1000);
  near(time, to, 'frame by frame');
});

test('on every beat both runs have the answers the recording has by then', () => {
  const answers = JSON.parse(shipped).legs.map(({ moments }) => {
    const slept = moments.find(({ what }) => what === 'the machine is hibernated').at;
    return moments.filter(({ what }) => what.startsWith('has the answer to request')).map(({ at }) => at - slept);
  });
  const wrong = timeline.beats.flatMap((beat) =>
    legs.flatMap((leg, index) => {
      const due = answers[index].filter((at) => at <= beat).length;
      const { answered } = stateAt(leg, timeline.toLeg(leg, beat));
      return answered === due ? [] : [`${leg.holdfast ? 'with' : 'without'} Holdfast at ${beat}: ${answered}, not ${due}`];
    }),
  );
  assert.deepEqual(wrong, []);
});

test('the ends of the axis are its ends to the last digit, at every width', () => {
  const { from, to } = timeline;
  const wrong = Array.from({ length: 1801 }, (_, more) => 200 + more).filter((width) => {
    const { toX, toTime } = scaleOf(timeline, width);
    return toTime(0) !== from || toTime(width) !== to || toX(from) !== 0 || toX(to) !== width;
  });
  assert.deepEqual(wrong, []);
});
