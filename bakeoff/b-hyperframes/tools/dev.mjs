// Dev harness (not used by run.sh): render frames in Node, write 1080x1920 raw RGB24 to stdout path args.
// usage: node tools/dev.mjs <outdir> <n> [<n>...]   (writes <outdir>/f<n>.rgba as 1080x1920 RGBA)
import { readFileSync, writeFileSync } from 'node:fs';
import '../src/lake.js';
const scene = JSON.parse(readFileSync(new URL('../../scene/lake-drop.json', import.meta.url), 'utf8'));
const [outdir, ...ns] = process.argv.slice(2);
const R = globalThis.LakeDrop.create(scene);
const u32 = new Uint32Array(R.OW * R.OH);
for (const n of ns.map(Number)) {
  const t0 = performance.now();
  R.blit(R.render(n), u32);
  writeFileSync(`${outdir}/f${n}.rgba`, Buffer.from(u32.buffer));
  console.error('frame', n, (performance.now() - t0).toFixed(0), 'ms');
}
