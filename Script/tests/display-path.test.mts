import assert from 'node:assert/strict';
import test from 'node:test';

import { joinDisplayPath } from '#core/shared/format.ts';

/// Match Rust's display_join_spells_the_far_machine_and_never_doubles_a_separator so CSV and UI paths agree.
test('display joining matches the Rust arbiter, including repeated trailing separators', () => {
  assert.equal(joinDisplayPath('/mnt/share', 'a/b.txt'), '/mnt/share/a/b.txt');
  assert.equal(
    joinDisplayPath('C:\\root', 'a/b.txt'),
    'C:\\root\\a\\b.txt',
    'a windows-spelled root takes windows separators throughout',
  );

  assert.equal(joinDisplayPath('//server/share//', 'a.txt'), '//server/share/a.txt');
  assert.equal(joinDisplayPath('C:\\root\\\\', 'a.txt'), 'C:\\root\\a.txt');
  assert.equal(joinDisplayPath('/mnt/share/', 'a.txt'), '/mnt/share/a.txt');
});
