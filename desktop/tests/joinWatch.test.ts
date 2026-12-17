import assert from "node:assert/strict";
import test from "node:test";
import { joinWatch } from "../src/lib/joinWatch.ts";

test("a launch with no initial event recovers, never polls hidden tabs and expires", async () => {
  let now = 0, visible = false;
  const received: string[][] = [];
  const watch = joinWatch(async () => ["first"], rows => received.push(rows),
    () => false, () => now, () => visible);
  watch.launched();
  now = 5000;
  await watch.check();
  assert.deepEqual(received, []);
  visible = true;
  await watch.check();
  assert.deepEqual(received, [["first"]]);
  now = 30000;
  await watch.check();
  assert.equal(received.length, 1);
});

test("a new launch invalidates an older read but is not itself a worker snapshot", async () => {
  let now = 0;
  const pending = Promise.withResolvers<string[]>();
  const received: string[][] = [];
  const watch = joinWatch(() => pending.promise, rows => received.push(rows), () => true, () => now);
  now = 5000;
  const first = watch.check();
  const revision = watch.revision();
  watch.launched();
  pending.resolve([]);
  await first;
  assert.equal(watch.revision(), revision);
  assert.deepEqual(received, []);
});

test("a later worker event wins over a slow startup snapshot, including an empty list", () => {
  const watch = joinWatch(async () => [], () => {}, () => true);
  const before = watch.revision();
  watch.pushed();
  assert.notEqual(before, watch.revision());
});

test("quiet joins recover without polling healthy, hidden or completed sessions", async () => {
  let now = 0, reads = 0, waiting = false;
  const received: string[][] = [];
  const watch = joinWatch(async () => {
    reads++;
    return ["ready"];
  }, rows => received.push(rows), () => waiting, () => now);
  now = 8000;
  await watch.check();
  waiting = true;
  watch.pushed();
  now += 3999;
  await watch.check();
  assert.equal(reads, 0);
  now++;
  await watch.check();
  assert.deepEqual(received, [["ready"]]);
  waiting = false;
  now += 8000;
  await watch.check();
  assert.equal(reads, 1);
});

test("only one read can run and no stale response can undo a push", async () => {
  let now = 0, reads = 0;
  const pending = Promise.withResolvers<string[]>();
  const received: string[][] = [];
  const watch = joinWatch(() => {
    reads++;
    return pending.promise;
  }, rows => received.push(rows), () => true, () => now);
  now = 5000;
  const first = watch.check();
  now += 5000;
  await watch.check();
  watch.pushed();
  pending.resolve(["replicating"]);
  await first;
  assert.equal(reads, 1);
  assert.deepEqual(received, []);
});

test("failed and expired reads preserve the last list and back off before retrying", async () => {
  let now = 0, reads = 0;
  const received: string[][] = [];
  const watch = joinWatch<string>(async () => {
    if (++reads === 1) throw new Error("offline");
    return reads === 2 ? null : [];
  }, rows => received.push(rows), () => true, () => now);
  for (now of [4000, 6000, 8000, 10000, 12000]) await watch.check();
  assert.equal(reads, 3);
  assert.deepEqual(received, [[]]);
});
