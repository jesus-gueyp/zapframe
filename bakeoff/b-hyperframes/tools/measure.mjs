// usage: node tools/measure.mjs <cmd> [args...]  -> prints {"elapsed_s":..,"max_rss_mb":..} on fd 3 (stdout of this script).
// Peak RSS = max of (a) sampled sum of RSS over the whole process tree (ps, every 100 ms, covers the Chromium
// children while they live) and (b) `/usr/bin/time -l` maximum resident set size (largest single reaped process).
import { spawn, spawnSync } from 'node:child_process';
const cmd = process.argv.slice(2);
const t0 = performance.now();
const child = spawn('/usr/bin/time', ['-l', ...cmd], { stdio: ['ignore', 'inherit', 'pipe'] });
let err = '';
child.stderr.on('data', (d) => { err += d; });
let peakTree = 0;
const sample = () => {
  const r = spawnSync('ps', ['-axo', 'pid=,ppid=,rss=']);
  const rows = r.stdout.toString().trim().split('\n').map((l) => l.trim().split(/\s+/).map(Number));
  const kids = new Map();
  for (const [pid, ppid, rss] of rows) { if (!kids.has(ppid)) kids.set(ppid, []); kids.get(ppid).push([pid, rss]); }
  let sum = 0; const stack = [child.pid];
  const seen = new Set();
  while (stack.length) {
    const p = stack.pop(); if (seen.has(p)) continue; seen.add(p);
    const own = rows.find((x) => x[0] === p); if (own) sum += own[2];
    for (const [k] of kids.get(p) || []) stack.push(k);
  }
  if (sum > peakTree) peakTree = sum;
};
const iv = setInterval(sample, 100);
child.on('close', (code) => {
  clearInterval(iv);
  if (code) process.stderr.write(err);
  const m = /(\d+)\s+maximum resident set size/.exec(err);
  const timeRss = m ? Number(m[1]) / 1048576 : 0; // bytes -> MB on macOS
  const treeRss = peakTree / 1024; // KB -> MB
  console.log(JSON.stringify({ elapsed_s: (performance.now() - t0) / 1000, max_rss_mb: Math.max(timeRss, treeRss), time_l_mb: timeRss, tree_mb: treeRss, code }));
  process.exit(code);
});
