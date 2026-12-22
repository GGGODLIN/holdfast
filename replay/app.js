import { drawAxis, drawStrip } from './drawing.js';
import { parseRecording, RecordingError, stateAt } from './recording.js';
import { advance, beatAfter, beatAt, beatBefore, paceAt, scaleOf, timelineOf } from './timeline.js';
import {
  clockOf,
  connectionOf,
  dialogueOf,
  headlineOf,
  machineOf,
  nameOf,
  paceOf,
  resultsOf,
  spokenOf,
  summaryOf,
  verdictOf,
  whenOf,
} from './words.js';

const byId = (id) => document.getElementById(id);
const still = matchMedia('(prefers-reduced-motion: reduce)');

const make = (name, text, attributes = {}) => {
  const element = Object.assign(document.createElement(name), attributes);
  element.textContent = text;
  return element;
};
const rowOf = (...cells) => {
  const row = document.createElement('tr');
  row.append(...cells);
  return row;
};
const copyOf = (id) => {
  const element = byId(id).content.firstElementChild.cloneNode(true);
  const parts = Object.fromEntries([...element.querySelectorAll('[data-part]')].map((part) => [part.dataset.part, part]));
  return { element, parts };
};
// Asked many times a second, when most of it is as it was.
const write = (element, text) => {
  if (element.textContent !== text) element.textContent = text;
};
const mark = (element, name, value) => {
  if (element.dataset[name] !== value) element.dataset[name] = value;
};

const load = async () => {
  const response = await fetch(new URL('./recording.json', import.meta.url)).catch(() => null);
  if (!response?.ok) throw new RecordingError('the server does not give it out');
  return parseRecording(await response.text());
};

/** The line above a run: where its machine is, who said what last, and which requests are answered. */
const liveOf = (leg, parts) => {
  const boxes = leg.requests.map(({ id }) => make('li', String(id)));
  parts.tally.append(...boxes);
  return (state, at) => {
    const { client, by, reply } = dialogueOf(leg, state, at);
    write(parts.connection, connectionOf(state, at));
    mark(parts.connection, 'state', state.connection);
    parts.where.hidden = at < 0;
    write(parts.machine, at < 0 ? '' : machineOf(state, at));
    parts.who.hidden = state.act === null;
    write(parts.client, client);
    write(parts.by, by ?? '');
    write(parts.reply, reply);
    mark(parts.answer, 'tone', by ?? 'none');
    write(parts.answered, `${state.answered} answered`);
    boxes.forEach((box, index) => mark(box, 'status', state.requests[index]));
  };
};

const packetOf = ({ client, taps }, { at, device, out, from, flags, length }) => {
  const whose = { [taps.client]: 'client’s tap', [taps.machine]: 'machine’s tap' }[device] ?? 'neither’s tap';
  const tap = make('td', `${device} `);
  tap.append(make('i', whose));
  return rowOf(
    make('td', at.toFixed(6)),
    tap,
    make('td', out ? 'out' : 'in'),
    make('td', from.startsWith(`${client}.`) ? 'client > machine' : 'machine > client'),
    make('td', `[${flags}]`),
    make('td', String(length)),
  );
};

/** The packets of the last exchange, as far as they were seen. */
const wireOf = (leg, parts) => {
  parts.name.textContent = nameOf(leg);
  let listed = null;
  return (state, at) => {
    write(parts.when, at < 0 ? 'not started yet' : `${Math.min(at, leg.end).toFixed(3)} s into its recording`);
    write(parts.verdict, verdictOf(leg, state, at));
    const packets = state.act?.packets.filter((packet) => packet.at <= at) ?? [];
    const last = packets.at(-1) ?? null;
    if (last === listed) return;
    listed = last;
    parts.packets.replaceChildren(...packets.map((packet) => packetOf(leg, packet)));
  };
};

const viewOf = (leg) => {
  const [run, wire] = [copyOf('leg'), copyOf('wire')];
  const strip = run.element.querySelector('svg');
  strip.id = leg.holdfast ? 'kept' : 'alone';
  strip.setAttribute('aria-label', summaryOf(leg));
  run.element.querySelector('h2').textContent = nameOf(leg);
  return { leg, strip, run: run.element, wire: wire.element, tell: [liveOf(leg, run.parts), wireOf(leg, wire.parts)] };
};

const fill = (recording, views) => {
  byId('version').textContent = recording.holdfast;
  byId('recorded').textContent = whenOf(recording.recorded);
  byId('environment').textContent = `virtax build ${recording.virtax}, Linux ${recording.kernel}, ${recording.architecture}`;
  byId('headline').textContent = headlineOf(recording);
  byId('results').tBodies[0].append(
    ...resultsOf(recording).map(([what, ...results]) =>
      rowOf(
        make('th', what, { scope: 'row' }),
        ...results.map(({ text, bad }) => make('td', text, { className: bad ? 'bad' : '' })),
      ),
    ),
  );
  byId('sheet').prepend(...views.map(({ run }) => run));
  byId('wires').append(...views.map(({ wire }) => wire));
  const most = Math.max(...views.flatMap(({ leg }) => leg.acts.map(({ packets }) => packets.length)));
  byId('wires').style.setProperty('--rows', String(most));
};

/** Keeps the time and moves it on while it plays. `show` is told of every change. */
const playerOf = (timeline, speed, show) => {
  // It opens on the whole run; playing begins at its beginning.
  let time = timeline.to;
  let playing = false;
  let before = 0;
  let frame = 0;
  const tell = () => show(time, playing);
  const tick = (now) => {
    // A tab that was away goes on from where it was left.
    const passed = Math.min(0.1, Math.max(0, (now - before) / 1000));
    before = now;
    time = advance(timeline, time, passed * speed());
    playing = time < timeline.to;
    if (playing) frame = requestAnimationFrame(tick);
    tell();
  };
  const halt = () => {
    playing = false;
    cancelAnimationFrame(frame);
  };
  const seek = (to) => {
    halt();
    time = to;
    tell();
  };
  const play = () => {
    playing = true;
    if (time >= timeline.to) time = timeline.from;
    before = performance.now();
    frame = requestAnimationFrame(tick);
  };
  const toggle = () => {
    if (playing) halt();
    else play();
    tell();
  };
  const next = () => seek(beatAfter(timeline, time));
  const previous = () => seek(beatBefore(timeline, time));
  return { tell, seek, toggle, next, previous };
};

/** Draws both runs as wide as there is room for, and shows a time on them. */
const stageOf = (timeline, views, speed) => {
  const [sheet, slider] = [byId('sheet'), byId('time')];
  let laid = null;
  const lay = () => {
    const gutter = Number.parseFloat(getComputedStyle(sheet).getPropertyValue('--gutter'));
    const width = sheet.clientWidth - gutter;
    if (width <= 0 || laid?.scale.width === width) return false;
    const scale = scaleOf(timeline, width);
    const margin = document.documentElement.clientWidth - sheet.getBoundingClientRect().right;
    const place = { timeline, scale, gutter, margin };
    laid = { scale, gutter, moves: views.map(({ leg, strip }) => drawStrip(strip, leg, place)) };
    drawAxis(byId('axis'), place);
    return true;
  };
  const show = (time, playing) => {
    // Without motion the playhead goes from event to event.
    const now = playing && still.matches ? beatAt(timeline, time) : time;
    const part = laid.scale.toX(now) / laid.scale.width;
    slider.value = String(part);
    slider.style.setProperty('--past', String(part));
    const states = views.map(({ leg, tell }, index) => {
      const at = timeline.toLeg(leg, now);
      const state = stateAt(leg, at);
      tell.forEach((one) => one(state, at));
      laid.moves[index](now, state);
      return { leg, state, at };
    });
    const pace = paceAt(timeline, now);
    write(byId('reading'), clockOf(now, pace < 1 ? 3 : 2));
    write(byId('pace'), paceOf(speed() * pace));
    write(byId('play'), playing ? 'Pause' : 'Play');
    // While it plays, only of its events: a screen reader would read out every frame.
    const spoken = spokenOf(playing ? beatAt(timeline, now) : now, states);
    if (slider.getAttribute('aria-valuetext') !== spoken) slider.setAttribute('aria-valuetext', spoken);
  };
  return {
    lay,
    show,
    timeOfSlider: () => laid.scale.toTime(Number(slider.value) * laid.scale.width),
    timeAt: (strip, clientX) => laid.scale.toTime(clientX - strip.getBoundingClientRect().left - laid.gutter),
  };
};

const listen = (timeline, player, stage, views, speeds) => {
  const slider = byId('time');
  slider.addEventListener('input', () => player.seek(stage.timeOfSlider()));
  byId('play').addEventListener('click', player.toggle);
  for (const choice of speeds) {
    choice.addEventListener('change', player.tell);
    // Chosen with a pointer, it gives the arrows and the space bar back to the timeline.
    choice.addEventListener('click', ({ detail }) => detail > 0 && slider.focus({ preventScroll: true }));
  }
  for (const { strip } of views) {
    strip.addEventListener('pointerdown', ({ button, pointerId, clientX }) => {
      if (button !== 0) return;
      strip.setPointerCapture(pointerId);
      player.seek(stage.timeAt(strip, clientX));
    });
    strip.addEventListener('pointermove', ({ pointerId, clientX }) => {
      if (strip.hasPointerCapture(pointerId)) player.seek(stage.timeAt(strip, clientX));
    });
  }
  const keys = {
    ArrowRight: player.next,
    ArrowLeft: player.previous,
    Home: () => player.seek(timeline.from),
    End: () => player.seek(timeline.to),
    ' ': player.toggle,
  };
  document.addEventListener('keydown', (event) => {
    const { key, target } = event;
    if (!keys[key] || event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return;
    // These have a use of their own for it.
    if (speeds.includes(target) || (key === ' ' && target.closest?.('a, button'))) return;
    event.preventDefault();
    keys[key]();
  });
};

const replay = (recording, views) => {
  const timeline = timelineOf(recording);
  const speeds = [...document.querySelectorAll('input[name=speed]')];
  const speed = () => Number(speeds.find(({ checked }) => checked).value);
  const stage = stageOf(timeline, views, speed);
  const player = playerOf(timeline, speed, stage.show);
  const relay = () => stage.lay() && player.tell();
  relay();
  new ResizeObserver(relay).observe(byId('sheet'));
  listen(timeline, player, stage, views, speeds);
};

try {
  const recording = await load();
  const views = [recording.alone, recording.kept].map(viewOf);
  fill(recording, views);
  byId('trouble').hidden = true;
  byId('results').hidden = false;
  byId('replay').hidden = false;
  replay(recording, views);
} catch (error) {
  const known = error instanceof RecordingError;
  byId('replay').remove();
  byId('results').remove();
  byId('headline').textContent = 'The recording cannot be shown';
  byId('trouble').textContent = `There is no replay and no result here: ${known ? error.message : 'this page failed on it'}.`;
  byId('trouble').dataset.refused = '';
  byId('trouble').hidden = false;
  if (!known) throw error;
}
