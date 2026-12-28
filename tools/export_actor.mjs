// Read 1.04 class and timeline tags without running ActionScript. Freeze actor
// placements once. Menus and gameplay share the same editable parts.
import { strict as assert } from 'node:assert';
import { createHash } from 'node:crypto';
import { mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { join } from 'node:path';

const root = fileURLToPath(new URL('../', import.meta.url));
const scratch = join(root, '.build/temp/actor-work/stage');
const input = readFileSync(join(root, '.build/import/pfeUI.swf'));
const digest = createHash('sha256').update(input).digest('hex');
const manifest = readFileSync(join(root, 'original/manifests/steam-26511491.csv'), 'utf8');
assert(manifest.split(/\r?\n/).some(row => row.includes('DLC/pfeUI.swf') && row.includes(digest)),
  'Input must match the Steam 1.04 manifest.');
assert.equal(input.toString('ascii', 0, 3), 'FWS');

function u16(n) {
  const b = Buffer.alloc(2);
  b.writeUInt16LE(n);
  return b;
}
function u32(n) {
  const b = Buffer.alloc(4);
  b.writeUInt32LE(n);
  return b;
}
function tag(type, ...fields) {
  const bytes = Buffer.concat(fields);
  return Buffer.concat([u16(type << 6 | 63), u32(bytes.length), bytes]);
}
function* tags(data, pos) {
  while (pos + 2 <= data.length) {
    const header = data.readUInt16LE(pos);
    const type = header >> 6;
    if (!type) return;
    pos += 2;
    let length = header & 63;
    if (length === 63) {
      length = data.readUInt32LE(pos);
      pos += 4;
    }
    assert(pos + length <= data.length);
    yield [type, data.subarray(pos, pos + length)];
    pos += length;
  }
  throw new Error('Missing SWF End tag');
}
function bits(...fields) {
  const out = [];
  let index = 0;
  for (const [length, value] of fields) {
    for (let k = length - 1; k >= 0; k--, index++) {
      out[index >> 3] |= ((value >> k) & 1) << (7 - (index & 7));
    }
  }
  return Buffer.from(out);
}
function reader(bytes, start = 0) {
  let bit = start * 8;
  function read(n, signed = false) {
    let value = 0;
    for (let k = 0; k < n; k++, bit++) {
      value = value << 1 | (bytes[bit >> 3] >> (7 - (bit & 7)) & 1);
    }
    return signed && n ? value << (32 - n) >> (32 - n) : value;
  }
  return { read, end: () => Math.ceil(bit / 8) };
}
function matrix(bytes, start) {
  const { read, end } = reader(bytes, start);
  const pair = divisor => {
    const n = read(5);
    return [read(n, true) / divisor, read(n, true) / divisor];
  };
  const [a, d] = read(1) ? pair(65536) : [1, 1];
  const [b, c] = read(1) ? pair(65536) : [0, 0];
  const [x, y] = pair(1); // translations remain in twips
  return { a, b, c, d, x, y, data: bytes.subarray(start, end()) };
}
function transformEnd(data, pos) {
  const { read, end } = reader(data, pos);
  const channels = (read(1) + read(1)) * 4;
  read(channels * read(4));
  return end();
}

const graphics = new Map();
const classes = new Map();
const rectBytes = Math.ceil((5 + 4 * (input[8] >> 3)) / 8);
assert.equal(input.readUInt16LE(8 + rectBytes) / 256, 30);
for (const [type, data] of tags(input, 12 + rectBytes)) {
  if ([2, 22, 32, 39, 46, 83].includes(type)) {
    graphics.set(data.readUInt16LE(), { type, data });
  } else if (type === 76) { // SymbolClass
    let pos = 2;
    for (let count = data.readUInt16LE(); count; count--) {
      const end = data.indexOf(0, pos + 2);
      classes.set(data.toString('utf8', pos + 2, end), data.readUInt16LE(pos));
      pos = end + 1;
    }
  }
}

// Retain all placements including skew, masks, alpha and reusable depths.
// Only named effects hidden at rest (e.g. magic glow) are filtered later.
const timelines = new Map();
function timeline(id) {
  if (timelines.has(id)) return timelines.get(id);
  const { type, data } = graphics.get(id);
  assert.equal(type, 39);
  const frames = [null]; // Flash indices start at 1.
  const layers = new Map();
  const labels = new Map();
  for (const [code, bytes] of tags(data, 4)) {
    if (code === 1) {
      frames.push([...layers.values()].sort((a, b) => a.depth - b.depth));
    } else if (code === 43) {
      labels.set(bytes.toString('utf8', 0, bytes.indexOf(0)), frames.length);
    } else if (code === 28) {
      layers.delete(bytes.readUInt16LE());
    } else if (code === 26 || code === 70) {
      const flags = bytes[0];
      const extra = code === 70 ? bytes[1] : 0;
      assert.equal(extra & ~6, 0, 'Unexpected PlaceObject3 effect in actor');
      let p = code === 70 ? 2 : 1;
      const depth = bytes.readUInt16LE(p);
      p += 2;
      const item = flags & 1 ? { ...layers.get(depth) } : { depth };
      if (flags & 2) {
        item.id = bytes.readUInt16LE(p);
        p += 2;
      }
      if (flags & 4) {
        item.matrix = matrix(bytes, p);
        p += item.matrix.data.length;
      }
      if (flags & 8) {
        const end = transformEnd(bytes, p);
        item.color = bytes.subarray(p, end);
        p = end;
      }
      if (flags & 16) {
        item.ratio = bytes.subarray(p, p + 2);
        p += 2;
      }
      if (flags & 32) {
        const end = bytes.indexOf(0, p);
        item.name = bytes.toString('utf8', p, end);
        p = end + 1;
      }
      if (flags & 64) item.clip = bytes.subarray(p, p + 2);
      assert(item.id && item.depth === depth);
      layers.set(depth, item);
    }
  }
  assert.equal(frames.length, data.readUInt16LE(2) + 1);
  const result = { frames, labels };
  timelines.set(id, result);
  return result;
}

const player = timeline(classes.get('visualPlayer'));
const osn = player.frames[1].find(layer => layer.name === 'osn');
assert.deepEqual([osn.matrix.b, osn.matrix.c, osn.matrix.x, osn.matrix.y], [0, 0, 0, 0]);
assert.equal(osn.matrix.a, osn.matrix.d);
const poses = timeline(osn.id);
const samples = [];
function clip(name, label, options = {}) {
  const [body] = poses.frames[poses.labels.get(label)];
  assert.deepEqual(body.matrix.data, Buffer.from([0]));
  const { frames, labels } = timeline(body.id);
  const start = typeof options.from === 'string' ? labels.get(options.from) : options.from ?? 1;
  const stop = options.end ?? frames.length; // exclusive, skip script-only goto frames
  assert(start > 0 && start < stop && stop <= frames.length);
  for (let left = 0; left <= 1; left++) {
    for (let i = start; i < stop; i++) {
      samples.push({ clip: name, left, frame: i - start + 1,
        body: body.id, source: i, eyeFrame: options.eyeFrame?.(i) });
    }
  }
}

// body_stay, body_walk, body_trot and body_kick contain frame scripts.
// Redirect and stop markers are not repeated as extra interpolation samples.
clip('idle', 'stay', { end: 2 });
clip('crouch', 'stay', { from: 'sit', end: 3 });
clip('crouch_in', 'stay', { from: 'down', end: 11 });
clip('crouch_out', 'stay', { from: 'up', end: 20 });
clip('crouch_land', 'stay', { from: 'downjump', end: 26 });
clip('land', 'stay', { from: 'jump', end: 76 });
clip('trot', 'trot', { end: 18 });
clip('trot_up', 'trot_up', { end: 18 });
clip('trot_down', 'trot_down', { end: 18 });
clip('walk', 'walk', { end: 26 });
clip('run', 'run');
clip('crawl', 'polz');
clip('roll', 'roll', { end: 16 });
clip('jump', 'jump');
clip('fall', 'pinok');
// body_levit_484 has two entrances, redirects at 50/65 and stops at 75.
clip('levitate', 'levit', { end: 76 });
clip('swim', 'plav');
clip('climb', 'laz');
clip('punch', 'punch', { end: 14 });
clip('kick', 'kick', { end: 14 });
// UnitPlayer.animate exits each free pose at frame 49. getStayFrame
// selects a standing or crouched balance pose directly from stay 27..70.
clip('free_one', 'free1', { end: 50 });
clip('free_two', 'free2', { end: 50 });
clip('free_three', 'free3', { end: 50 });
clip('balance', 'stay', { from: 27, end: 71 });
// body_die_476 and body_res_479 stop on frames 40 and 98. The opening
// script jumps straight to the last die frame, then plays res from frame 1.
clip('die', 'die', { eyeFrame: i => i < 17 ? 2 : 3 });
clip('res', 'res', { eyeFrame: i => i < 13 || (i >= 23 && i < 26) ? 3 : 1 });
// Each cover track stops on its "un" label (10, 20, 20). The exit resumes
// from that same pose, so preserve the whole track and the authored indices.
const eyesOpen = { eyeFrame: () => 1 };
clip('cover_recess', 'lurk1', eyesOpen);
clip('cover_edge', 'lurk2', eyesOpen);
clip('cover_center', 'lurk3', eyesOpen);

// Only the coat needs a single, tintable frame. Hair layers and the iris
// select their own channels below. Runtime appearance supplies all colors.
const choices = new Map();
for (const name of ['sleg2a0_4', 'sleg10_6', 'fleg10_10', 'fleg20_12', 'fleg30_14',
  'korpus0_19', 'neck0_21', 'morda0_27', 'ear0_34', 'horn_35', 'fleg3a0_51',
  'sleg20_53', 'horn2_48']) {
  const id = classes.get('pfe_fla.' + name);
  assert(id, 'Missing tint target ' + name);
  choices.set(id, 0);
}
const eye = classes.get('pfe_fla.eye_28');
const tail = classes.get('pfe_fla.tail_run_453');
const face = classes.get('pfe_fla.morda_26');
const standing = poses.frames[poses.labels.get('stay')][0].id;
const headGroup = timeline(standing).frames[1].find(l => l.name === 'head').id;
const hindLeg = timeline(standing).frames[1].find(l => l.name === 'sleg1').id;
const portraitBody = classes.get('visBodyStay');

// Obj.setHair changes the two layers together. Only isolate the small
// component timelines, so a new style never duplicates a pose or an outfit.
choices.set(classes.get('pfe_fla.zrak_30'), 3);
choices.set(classes.get('pfe_fla.eye0_29'), 5);
// Obj.setMorda switches the tinted face independently of blinks and headgear.
choices.set(classes.get('pfe_fla.morda0_27'), 7);
// lwing/rwing stop at 1 (folded), play 2..9, and jump from 10 to 2.
// Frame 11 belongs to the separately articulated alicorn armor.
for (const part of ['lwing_442', 'rwing_448']) {
  const id = classes.get('pfe_fla.' + part);
  assert.equal(timeline(id).frames.length - 1, 11);
  choices.set(id, 6);
}
const runningHair = new Set();
const runningStrands = new Set();
for (const name of ['tail_15', 'tail_run_453', 'hair_31', 'mane_22', 'mane_run_464']) {
  const id = classes.get('pfe_fla.' + name);
  for (const layer of timeline(id).frames[1]) {
    assert(['h0', 'h1'].includes(layer.name));
    choices.set(layer.id, layer.name === 'h0' ? 1 : 2);
    if (id === tail) {
      runningHair.add(layer.id);
      for (const [strand] of timeline(layer.id).frames.slice(1)) runningStrands.add(strand.id);
    }
  }
}

// These component frame scripts call Obj.setArmor. Their frame numbers
// differ even for the same outfit. Parts without its label stay on frame 1.
const armorParts = new Set([
  'sleg3a_3', 'sleg1_5', 'fleg1_9', 'fleg2_11', 'fleg3_13', 'korpus_18',
  'neck_20', 'morda_26', 'fleg3a_50', 'sleg3_52',
].map(name => {
  const id = classes.get('pfe_fla.' + name);
  assert(id, 'Missing armor timeline ' + name);
  return id;
}));
// Obj.setArmor selects a label on each component independently. Reuse
// a single choice table across every animation, including both eye poses
// of the head. Obj.setVisible affects mane and mane_run only.
const maneParts = new Set(['mane_22', 'mane_run_464'].map(name => classes.get('pfe_fla.' + name)));
const wardrobe = new Set(['']);
for (const part of armorParts) {
  for (const label of timeline(part).labels.keys()) wardrobe.add(label);
}
const outfits = [...wardrobe].sort();
const covered = new Set();
const [fields, ...rows] = readFileSync(join(root, '.build/reference/scene/armor.csv'), 'utf8')
  .trim().split(/\r?\n/).map(row => row.split(','));
const hide = fields.indexOf('hide');
assert(hide >= 0 && fields[0] === 'id');
for (const row of rows) {
  if (Number(row[hide])) covered.add(row[0]);
}
const roots = ['key,symbol,a,b,c,d,x,y'];

function placement(depth, id, transform, color, ratio, clip) {
  const flags = 6 | (color ? 8 : 0) | (ratio ? 16 : 0) | (clip ? 64 : 0);
  return tag(26, Buffer.from([flags]), u16(depth), u16(id), transform,
    ...[color, ratio, clip].filter(Boolean));
}

// otherVisual copies the distal foreleg's position and rotation. The band
// keeps its own size; the legs are animated with nonuniform scale and shear.
function bandAt({ a, b, x, y }) {
  const r = Math.hypot(a, b);
  const c = Math.round(65536 * a / r);
  const s = Math.round(65536 * b / r);
  return bits([1, 1], [5, 18], [18, c], [18, c], [1, 1], [5, 18], [18, s], [18, -s],
    [5, 16], [16, x], [16, y]);
}

const definitions = [];
const usedShapes = new Set();
const frozen = new Map();
let nextId = Math.max(...graphics.keys()) + 1;
const parts = [['outfits', ...outfits].join(',')];
let empty;
function invisible() {
  if (!empty) {
    empty = nextId++;
    definitions.push(tag(39, u16(empty), u16(1), tag(1), tag(0)));
  }
  return empty;
}
function choice(slot, frames) {
  const id = nextId++;
  parts.push([id, slot, ...frames].join(','));
  return id;
}

// Frame 11 has an independently pivoted outer wing. Preserve the joint
// registration and scale while changing its angle in source speed units.
function pivotWing({ a, b, x, y }, degrees) {
  const r = Math.hypot(a, b);
  const c = Math.round(65536 * r * Math.cos(degrees * Math.PI / 180));
  const s = Math.round(65536 * r * Math.sin(degrees * Math.PI / 180));
  return bits([1, 1], [5, 18], [18, c], [18, c], [1, 1], [5, 18], [18, s], [18, -s],
    [5, 16], [16, x], [16, y]);
}

function freeze(id, sample, hideMark = false, variant = 0) {
  const { type, data } = graphics.get(id);
  if (type !== 39) {
    if (!usedShapes.has(id)) {
      definitions.push(tag(type, data));
      usedShapes.add(id);
    }
    return id;
  }
  if (!variant && (armorParts.has(id) || maneParts.has(id))) {
    const key = ['outfit', id, hideMark, id === face && sample.eyeFrame, id === face && sample.showMagic].join('/');
    if (frozen.has(key)) return frozen.get(key);
    const labels = timeline(id).labels;
    const result = choice(8, outfits.map(name => {
      if (maneParts.has(id) && covered.has(name)) return invisible();
      return freeze(id, sample, hideMark, labels.get(name) ?? 1);
    }));
    frozen.set(key, result);
    return result;
  }
  if (!variant && choices.has(id)) {
    const slot = choices.get(id);
    const key = ['choice', id, runningHair.has(id) && sample.source].join('/');
    if (frozen.has(key)) return frozen.get(key);
    const count = [1, 5, 5, 1, 1, 6, 9, 3][slot];
    if (count > 1 && slot !== 6) assert.equal(timeline(id).frames.length - 1, count);
    const frames = Array.from({ length: count }, (_, n) => freeze(id, sample, hideMark, n + 1));
    if (slot === 6) {
      const rate = id === classes.get('pfe_fla.rwing_448') ? 1.6 : 1.2;
      for (let dx = 0; dx <= 40; ++dx) {
        frames.push(freeze(id, { ...sample, wingAngle: 50 - dx * rate }, hideMark, 11));
      }
    }
    const result = choice(slot, frames);
    frozen.set(key, result);
    return result;
  }
  const body = id === sample.body;
  const frame = variant || (body ? sample.source
    : id === eye ? (sample.eyeFrame ?? 1)
    : runningStrands.has(id) ? sample.source + 2 : 1);
  const key = [id, frame, hideMark, body && sample.left, sample.wingAngle,
    (id === headGroup || id === face || body) && sample.eyeFrame,
    (id === portraitBody || id === headGroup || id === face) && sample.showMagic,
    (id === tail || runningHair.has(id)) && sample.source].join('/');
  if (frozen.has(key)) return frozen.get(key);
  const layers = timeline(id).frames[frame];
  assert(layers, 'Invalid component frame ' + id + '/' + frame);
  // Both legs reuse the same symbol. Instance names disappear in some
  // clips, but the far leg always draws first, even when mirrored.
  const innerLeg = body || id === portraitBody ? layers.find(layer => layer.id === hindLeg) : undefined;
  const placed = [];
  for (const layer of layers) {
    if (layer.name === 'magic' && !sample.showMagic) continue;
    if (hideMark && layer.name === 'mark') continue;
    if (body && layer.name === (sample.left ? 'pip1' : 'pip2')) continue;
    let transform = layer.matrix.data;
    if (layer.name === 'wing2' && sample.wingAngle !== undefined) {
      transform = pivotWing(layer.matrix, sample.wingAngle);
    }
    if (body && layer.name === (sample.left ? 'pip2' : 'pip1')) {
      const leg = layers.find(l => l.name === (sample.left ? 'flleg3' : 'frleg3'));
      if (leg) transform = bandAt(leg.matrix);
    }
    const part = freeze(layer.id, sample, layer === innerLeg);
    const child = layer.name === 'magic' ? choice(4, [part])
      : id === headGroup && layer.name === 'morda' ? choice(9, [part]) : part;
    const color = choices.has(layer.id) ? null : layer.color;
    placed.push(placement(layer.depth, child, transform, color,
      graphics.get(layer.id).type === 46 ? layer.ratio : null, layer.clip));
  }
  const result = nextId++;
  frozen.set(key, result);
  definitions.push(tag(39, u16(result), u16(1), ...placed, tag(1), tag(0)));
  return result;
}

const portrait = freeze(portraitBody, { source: 1 });
roots.push(['portrait', portrait, 1, 0, 0, 1, 0, 0].join(','));
// Appear and mainNewOn display the chosen magic color. PipPage and
// PipPageOpt.showSaveInfo explicitly hide this layer on a saved outfit.
const customize = freeze(portraitBody, { source: 1, showMagic: true });
roots.push(['portrait/customize', customize, 1, 0, 0, 1, 0, 0].join(','));

// UnitPlayer.ratOn hides osn. Its sibling rat is a single, independently
// placed shape, with no outfit, blink or running timeline.
const rat = player.frames[1].find(layer => layer.name === 'rat');
assert.equal(timeline(rat.id).frames.length, 2); // frame numbers are 1-based
const ratPose = freeze(rat.id, { source: 1 });
const { a, b, c, d, x, y } = rat.matrix;
roots.push(['form/rat', ratPose, a, b, c, d, x / 20, y / 20].join(','));

// Magic has independent opacity. Keep the full head transform relative to
// the foot. Eye changes and the Pip-Buck side do not affect the magic.
function horn() {
  const child = (id, name) => timeline(id).frames[1].find(layer => layer.name === name);
  const morda = child(headGroup, 'morda');
  const magic = child(morda.id, 'magic');
  const [shape] = timeline(magic.id).frames[1];
  for (const { matrix: m } of [morda, magic, shape]) {
    assert.deepEqual([m.a, m.b, m.c, m.d], [1, 0, 0, 1]);
  }
  const localX = shape.matrix.x + magic.matrix.x + morda.matrix.x;
  const localY = shape.matrix.y + magic.matrix.y + morda.matrix.y;
  const image = choice(4, [freeze(shape.id, {})]);
  for (const { body, source, clip, left, frame } of samples) {
    if (left) continue;
    const head = timeline(body).frames[source].find(layer => layer.name === 'head');
    assert.equal(head.id, headGroup);
    const { a, b, c, d, x, y } = head.matrix;
    const scale = osn.matrix.a;
    roots.push([`horn/${clip}/${frame}`, image, a * scale, b * scale, c * scale, d * scale,
      (x + a * localX + c * localY) * scale / 20,
      (y + b * localX + d * localY) * scale / 20].join(','));
  }
}
horn();

// Only poses with independent blinking need the two extra eye tracks.
for (const eyeState of [1, 2, 3]) {
  for (const sample of samples) {
    const { clip, left, frame } = sample;
    if (eyeState !== 1 && sample.eyeFrame !== undefined) continue;
    const eyeFrame = sample.eyeFrame ?? eyeState;
    const key = ['actor', clip, left, frame, eyeState].join('/');
    const id = freeze(sample.body, { ...sample, eyeFrame });
    roots.push([key, id, osn.matrix.a, 0, 0, osn.matrix.d, 0, 0].join(','));
  }
}
mkdirSync(scratch, { recursive: true });
writeFileSync(join(scratch, 'vector-actor.tags'), Buffer.concat([...definitions, tag(0)]));
writeFileSync(join(scratch, 'vector-actor.csv'), roots.join('\n') + '\n');
writeFileSync(join(scratch, 'vector-parts.csv'), parts.join('\n') + '\n');
