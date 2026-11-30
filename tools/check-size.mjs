// Fails the build when a setup file is over the size budget (default 100 MB).
//   node scripts/check-size.mjs <file or folder>... [--max-mb 100]
import { readdirSync, statSync } from 'node:fs';
import { join } from 'node:path';

const args = process.argv.slice(2);
const at = args.indexOf('--max-mb');
const maxMb = at >= 0 ? Number(args.splice(at, 2)[1]) : 100;
const limit = maxMb * 1000 * 1000;
const SETUP = /\.(exe|msi|deb|rpm|dmg|AppImage)$/;

const files = [];
const walk = (p) => {
  const s = statSync(p);
  if (s.isDirectory()) for (const name of readdirSync(p)) walk(join(p, name));
  else if (SETUP.test(p)) files.push([p, s.size]);
};
for (const p of args) walk(p);

if (!files.length) { console.error('No setup files found in', args.join(' ')); process.exit(1); }
let failed = false;
for (const [file, size] of files) {
  const over = size > limit;
  failed ||= over;
  console.log(`${over ? 'TOO BIG' : 'ok     '}  ${(size / 1e6).toFixed(1).padStart(6)} MB  ${file}`);
}
if (failed) { console.error(`A setup is over ${maxMb} MB.`); process.exit(1); }
