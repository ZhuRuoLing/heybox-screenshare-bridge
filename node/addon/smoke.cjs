'use strict';

const assert = require('node:assert/strict');

async function main() {
  const bridge = require('./heybox_screenshare_bridge.node');
  const hwnd = bridge.getTargetHwnd();
  assert.match(hwnd, /^[1-9][0-9]*$/);
  assert.throws(() => bridge.prepare('18446744073709551616'), /out of range/);
  assert.throws(() => bridge.release(-1n), /session token/);
  const stale = hwnd === '1' ? '2' : '1';
  assert.equal(await bridge.prepare(stale), null);
  await bridge.release(1n);
  assert.equal(bridge.getTargetHwnd(), hwnd);

  if (process.argv.includes('--cancel')) {
    assert.equal(await bridge.prepare(hwnd), null);
    assert.equal(bridge.getTargetHwnd(), hwnd);
  }
  if (process.argv.includes('--portal')) {
    const session = await bridge.prepare(hwnd);
    assert.ok(session && session.width > 0 && session.height > 0 && session.token > 0n);
    assert.equal(bridge.getTargetHwnd(), hwnd);
    await bridge.release(session.token + 1n);
    assert.equal(bridge.getTargetHwnd(), hwnd);
    await bridge.release(session.token);
    assert.notEqual(bridge.getTargetHwnd(), hwnd);
    assert.match(bridge.getTargetHwnd(), /^[1-9][0-9]*$/);
    await bridge.release(session.token);
  }
  console.log('Wayland bridge addon smoke passed');
}

main().catch((error) => {
  console.error(error);
  process.exitCode = 1;
});
