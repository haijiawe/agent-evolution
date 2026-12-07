// Protocol mirror check: the Rust wire structs and the TypeScript interfaces
// must name the same shapes and the same camelCase members.
//
// This is a parity gate, not a generator. A generator would need a Rust parser
// and a formatting policy that the tree has repeatedly rejected; what has
// actually drifted is a missing type or a renamed member, and both are cheap
// to catch from the source text.
const fs = require('node:fs');
const path = require('node:path');

const root = path.resolve(__dirname, '..');
const rustPath = path.join(root, 'crates', 'protocol', 'src', 'protocol.rs');
const tsPath = path.join(root, 'web', 'src', 'api', 'core', 'protocol.ts');

function read(file) {
  try {
    return fs.readFileSync(file, 'utf8');
  } catch (error) {
    console.error(`check-protocol: cannot read ${file}: ${error.message}`);
    process.exit(2);
  }
}

function camel(name) {
  return name.replace(/_([a-z0-9])/g, (_, letter) => letter.toUpperCase());
}

function rustShapes(source) {
  const shapes = new Map();
  const struct = /pub struct\s+(\w+)\s*\{([\s\S]*?)\n\}/g;
  for (const match of source.matchAll(struct)) {
    const name = match[1];
    const body = match[2];
    const fields = [];
    let rename = null;
    for (const rawLine of body.split('\n')) {
      const line = rawLine.trim();
      const renamed = line.match(/^#\[serde\(rename\s*=\s*"([^"]+)"\)\]$/);
      if (renamed) {
        rename = renamed[1];
        continue;
      }
      if (line.startsWith('#[')) continue;
      const field = line.match(/^pub\s+(\w+)\s*:/);
      if (!field) continue;
      fields.push(rename ?? camel(field[1]));
      rename = null;
    }
    shapes.set(name, fields);
  }
  return shapes;
}

function tsShapes(source) {
  const shapes = new Map();
  const interface_ = /export interface\s+(\w+)\s*(?:extends\s+[^\{]+)?\{([\s\S]*?)\n\}/g;
  for (const match of source.matchAll(interface_)) {
    const fields = [];
    for (const rawLine of match[2].split('\n')) {
      const line = rawLine.trim();
      if (line.startsWith('//') || line.startsWith('*') || line.startsWith('/**')) continue;
      const field = line.match(/^(\w+)\??\s*:/);
      if (field) fields.push(field[1]);
    }
    shapes.set(match[1], fields);
  }
  return shapes;
}

const rust = rustShapes(read(rustPath));
const tsSource = read(tsPath);
const ts = tsShapes(tsSource);
const tsExtends = new Set(
  [...tsSource.matchAll(/export interface\s+(\w+)\s+extends/g)].map((match) => match[1]),
);
const problems = [];

for (const [name, fields] of rust) {
  const mirror = ts.get(name);
  if (!mirror) {
    problems.push(`missing TypeScript interface: ${name}`);
    continue;
  }
  if (tsExtends.has(name)) continue;
  const missing = fields.filter((field) => !mirror.includes(field));
  const extra = mirror.filter((field) => !fields.includes(field));
  if (missing.length > 0) problems.push(`${name}: missing members ${missing.join(', ')}`);
  if (extra.length > 0) problems.push(`${name}: extra members ${extra.join(', ')}`);
}

for (const name of ts.keys()) {
  if (!rust.has(name)) problems.push(`TypeScript interface has no Rust shape: ${name}`);
}

if (problems.length > 0) {
  for (const problem of problems) console.error(`check-protocol: ${problem}`);
  console.error(`check-protocol: ${problems.length} problem(s); ${rust.size} Rust shapes, ${ts.size} TS interfaces`);
  process.exit(1);
}

console.log(`check-protocol: ok (${rust.size} shapes in both files)`);
