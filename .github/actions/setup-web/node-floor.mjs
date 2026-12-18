// Fails unless the running Node is at least the floor of `engines.node` (`>=X.Y.Z`) in the
// package.json given (RD-1590-12): setup-node takes the newest Node 26 the runner offers, and pnpm
// only warns below `engines` (no engineStrict). 26.15.1 fixes CVE-2026-143945 in JSON.parse.
//
//   node .github/actions/setup-web/node-floor.mjs web/package.json
import { readFileSync } from "node:fs";

const file = process.argv[2] ?? "web/package.json";
const range = JSON.parse(readFileSync(file, "utf8")).engines?.node ?? "";
const floor = /^>=(\d+)\.(\d+)\.(\d+)$/.exec(range);
if (!floor) {
  console.error(`::error::${file}: engines.node is "${range}", not ">=X.Y.Z"`);
  process.exit(1);
}
const want = floor.slice(1).map(Number);
const have = process.versions.node.split(".").map(Number);
const order = want.map((part, index) => have[index] - part).find((diff) => diff !== 0) ?? 0;
if (order < 0) {
  console.error(`::error::Node ${process.versions.node} is below ${file}'s floor ${range}`);
  process.exit(1);
}
console.log(`Node ${process.versions.node}, at least ${file}'s floor ${range}`);
