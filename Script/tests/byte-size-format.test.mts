import assert from 'node:assert/strict';
import test from 'node:test';

import { humanSize } from '#core/shared/format.ts';

/// Match Rust's bytes_use_binary_units_and_drop_decimals_under_1k so CLI history and desktop logs agree.
test('byte rendering matches the Rust arbiter away from ties', () => {
  assert.equal(humanSize(0), '0 B');
  assert.equal(humanSize(938), '938 B');
  assert.equal(humanSize(1024), '1.0 KiB');
  assert.equal(humanSize(1024 * 1024 * 3 / 2), '1.5 MiB');
  assert.equal(humanSize(1024 ** 4), '1.0 TiB');
  assert.equal(humanSize(1024 ** 5), '1024.0 TiB');
});

/// Binary units tie at .25 and .75. Rust rounds to even while toFixed rounds both upward.
test('exact tenths ties round half-to-even, matching Rust {:.1}', () => {
  assert.equal(humanSize(1280), '1.2 KiB', '1.25 KiB rounds to the even tenth');
  assert.equal(humanSize(2304), '2.2 KiB');
  assert.equal(humanSize(10_496), '10.2 KiB');
  assert.equal(humanSize(1_310_720), '1.2 MiB', 'exactly 1.25 MiB');
  assert.equal(humanSize(1_342_177_280), '1.2 GiB', 'exactly 1.25 GiB');
  assert.equal(humanSize(1_374_389_534_720), '1.2 TiB');

  assert.equal(humanSize(1792), '1.8 KiB', '1.75 KiB rounds to the even tenth upward');
  assert.equal(humanSize(1024 * 1024 * 7 / 4), '1.8 MiB');

  assert.equal(humanSize(1153), '1.1 KiB');
  assert.equal(humanSize(1234_567), '1.2 MiB');
});
