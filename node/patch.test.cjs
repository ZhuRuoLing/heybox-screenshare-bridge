'use strict';

const assert = require('node:assert/strict');
const { test } = require('node:test');
const { existsSync, mkdtempSync, readFileSync, rmSync } = require('node:fs');
const { tmpdir } = require('node:os');
const { join } = require('node:path');
const { runInNewContext } = require('node:vm');
const { createBridge } = require('./renderer-bridge.cjs');
const { stage, PICKER, RTC, TRTC, VOLC } = require('./patch.cjs');

function fixture(result = { token: 'session', width: 1680, height: 1050 }, releaseResult) {
  const calls = [];
  const native = {
    getTargetHwnd: () => '131160',
    prepare(id) {
      calls.push(['prepare', id]);
      return { promise: Promise.resolve(result), cancel: () => calls.push(['cancel']) };
    },
    async release(token) {
      calls.push(['release', token]);
      await releaseResult;
    },
  };
  return { bridge: createBridge(native), calls };
}

function deferred() {
  let resolve;
  const promise = new Promise((settle) => { resolve = settle; });
  return { promise, resolve };
}

function stageFixture(context) {
  const scratch = mkdtempSync(join(tmpdir(), 'heybox-ui-test-'));
  context.after(() => rmSync(scratch, { recursive: true, force: true }));
  const output = join(scratch, 'patch');
  stage(process.env.HEYBOX_APP_DIR, output);
  return output;
}

test('matches by HWND, only changes ByteRTC geometry, and releases the same lease', async () => {
  const { bridge, calls } = fixture();
  const item = { sourceId: 131160, source_info: { region_rect: { x: 0, width: 320 } } };
  assert.equal(bridge.label({ sourceId: 12, sourceName: bridge.label(item) }), undefined);
  assert.equal(bridge.isBridgeSource(item, 'screen'), false);
  assert.equal(await bridge.prepare(item), item);
  assert.deepEqual(item.source_info.region_rect, { x: 0, width: 1680, height: 1050 });
  await assert.rejects(bridge.prepare(item), /already in progress/);
  assert.equal(bridge.isPrepared(item), true);
  await assert.rejects(bridge.finishStop(item, () => { throw new Error('SDK stop failed'); }), /SDK stop failed/);
  assert.equal(bridge.isPrepared(item), false);
  assert.deepEqual(calls, [['prepare', '131160'], ['release', 'session']]);
});

test('describes the live hidden HWND for each native RTC and sizes it after Portal', async () => {
  let target = '131160';
  const bridge = createBridge({
    getTargetHwnd: () => target,
    prepare: () => ({ promise: Promise.resolve({ token: 1n, width: 854, height: 1752 }) }),
    release: async () => {},
  });
  const windows = [{ sourceId: 24, sourceName: 'ordinary window' }];
  const trtc = bridge.includeWindowSource(windows, 'trtc_electron')[1];
  assert.equal(trtc.sourceId, target);
  assert.equal(trtc.type, 0);
  assert.equal(trtc.isMinimizeWindow, false);
  assert.equal(bridge.label(trtc), '共享 Wayland 窗口…');
  await bridge.prepare(trtc);
  assert.deepEqual([trtc.width, trtc.height], [854, 1752]);
  await bridge.release(trtc);

  target = '131162';
  const sources = bridge.includeWindowSource(windows, 'volc_electron');
  const volc = sources[1];
  assert.equal(sources[0], windows[0]);
  assert.strictEqual(bridge.includeWindowSource(sources, 'volc_electron'), sources);
  assert.strictEqual(bridge.includeWindowSource(windows, 'heybox'), windows);
  assert.equal(bridge.isBridgeSource({ ...trtc }, 'window'), true);
  assert.equal(await bridge.prepare({ ...trtc }), null);
  assert.equal(volc.sourceId, 131162);
  await bridge.prepare(volc);
  assert.deepEqual(volc.source_info, {
    type: 1, source_id: 131162, source_name: volc.sourceName, application: '', pid: process.pid,
    primary_monitor: false, region_rect: { x: 0, y: 0, width: 854, height: 1752 },
  });
  await bridge.release(volc);
  target = null;
  assert.strictEqual(bridge.includeWindowSource(windows, 'volc_electron'), windows);
});

test('releases a native session that returns invalid geometry', async () => {
  const { bridge, calls } = fixture({ token: 1, width: 0, height: 20 });
  await assert.rejects(bridge.prepare({ sourceId: 131160 }), /invalid window geometry/);
  assert.deepEqual(calls, [['prepare', '131160'], ['release', 1]]);
});

test('leaving voice waits for native prepare and rollback of a late token', async () => {
  const { promise, resolve } = deferred();
  const released = deferred();
  const { bridge, calls } = fixture(promise, released.promise);
  const source = { sourceId: 131160 };
  const selection = bridge.prepare(source);
  const leaving = bridge.finishLeave(() => calls.push(['leave'])).then(() => calls.push(['reload']));
  assert.equal(bridge.hasSession(), true);
  assert.deepEqual(calls, [['prepare', '131160'], ['cancel']]);

  resolve({ token: 'late', width: 800, height: 600 });
  await Promise.resolve();
  assert.deepEqual(calls, [['prepare', '131160'], ['cancel'], ['release', 'late']]);
  released.resolve();
  assert.equal(await selection, null);
  await leaving;
  assert.equal(bridge.isPrepared(source), false);
  assert.equal(bridge.hasSession(), false);
  assert.deepEqual(calls, [['prepare', '131160'], ['cancel'], ['release', 'late'], ['leave'], ['reload']]);

  assert.equal(await bridge.prepare(source), source);
  await bridge.release(source);
});

test('dismissal cancels only the owning picker request and allows a retry after native completion', async () => {
  const { promise, resolve } = deferred();
  const { bridge, calls } = fixture(promise);
  const source = { sourceId: 131160 };
  const picker = {};
  const selection = bridge.prepare(source, picker);
  bridge.cancelPrepare({});
  assert.deepEqual(calls, [['prepare', '131160']]);
  bridge.cancelPrepare(picker);
  bridge.cancelPrepare(picker);
  assert.deepEqual(calls, [['prepare', '131160'], ['cancel']]);
  resolve(null);
  assert.equal(await selection, null);
  const retry = bridge.prepare(source, {});
  bridge.cancelPrepare(picker);
  assert.equal(await retry, null);
  assert.deepEqual(calls, [['prepare', '131160'], ['cancel'], ['prepare', '131160']]);
});

test('concurrent explicit stop and voice leave stop the SDK and release the token once', async () => {
  const { bridge, calls } = fixture();
  const source = { sourceId: 131160 };
  const { promise, resolve } = deferred();
  await bridge.prepare(source);
  const stopping = bridge.finishStop(source, () => {
    calls.push(['stop']);
    return promise;
  });
  const leaving = bridge.finishLeave(() => calls.push(['leave']), () => calls.push(['unexpected stop']));
  assert.equal(bridge.canStart(source), false);
  await Promise.resolve();
  assert.deepEqual(calls, [['prepare', '131160'], ['stop']]);
  resolve();
  await Promise.all([stopping, leaving]);
  assert.equal(bridge.hasSession(), false);
  assert.equal(calls.filter(([action]) => action === 'release').length, 1);
  assert.deepEqual(calls.filter(([action]) => action !== 'release'), [['prepare', '131160'], ['stop'], ['leave']]);
});

test('staged picker adds the hidden HWND without requesting an SDK preview for it', {
  skip: !process.env.HEYBOX_APP_DIR,
}, async (context) => {
  const output = stageFixture(context);
  const text = readFileSync(join(output, PICKER), 'utf8');
  const begin = text.indexOf('async handleInitSourceList(e)');
  const end = text.indexOf(',async handleSelect(e,t)', begin);
  const { bridge, calls } = fixture();
  const methods = runInNewContext(`({${text.slice(begin, end)}})`, {
    window: { heyboxWaylandBridge: bridge, requestAnimationFrame: (callback) => callback() },
    clientLog() {},
  });
  const screen = { sourceId: 131160 };
  const ordinary = { sourceId: 42 };
  const previews = [];
  let previewTask;
  const picker = Object.assign(Object.create(methods), {
    show: true,
    sourceListRequestId: 1,
    $rtc: {
      RtcType: 'volc_electron',
      getScreenCaptureSources: async () => [[screen], [ordinary]],
      getScreenCaptureSourcePreview: async (source) => { previews.push(source); },
    },
    initAudioExeList() {},
    $nextTick: (callback) => callback(),
    loadSourcePreviews(request) {
      previewTask = methods.loadSourcePreviews.call(this, request);
    },
  });
  await picker.handleInitSourceList(1);
  assert.equal(picker.shareScreenList[0], screen);
  assert.equal(picker.shareWindowList[0], ordinary);
  assert.equal(picker.shareWindowList[1].source_info.source_id, 131160);
  await previewTask;
  assert.deepEqual(previews, [screen, ordinary]);
  assert.deepEqual(calls, []);
});

test('staged selection handler waits for Portal, keeps normal selection, and rolls back', {
  skip: !process.env.HEYBOX_APP_DIR,
}, async (context) => {
  const output = stageFixture(context);
  assert.throws(() => stage(process.env.HEYBOX_APP_DIR, output), /EEXIST/);
  const text = readFileSync(join(output, PICKER), 'utf8');
  const method = text.slice(text.indexOf('async handleSelect(e,t)'), text.indexOf(',isDuplicateScreenShareSelect('));
  const modelStart = text.indexOf('model:{value:e.show');
  const model = text.slice(modelStart, text.indexOf(',expression:"show"', modelStart));
  const destroy = text.slice(text.indexOf('beforeDestroy(){'), text.indexOf(',methods:{toUpperCaseWithLetter'));

  async function select({ sourceId, result, succeeds = true, dismiss = false, destroying = false, leave = false }) {
    const nativeResult = deferred();
    const { bridge, calls } = fixture(dismiss || destroying ? nativeResult.promise : result);
    const handler = runInNewContext(`({${method}}).handleSelect`, {
      window: { heyboxWaylandBridge: bridge },
      clientLog() {},
    });
    const events = [];
    const picker = {
      show: true,
      sourceListRequestId: 1,
      selectParams: { frame_rate: 60 },
      isDuplicateScreenShareSelect: () => false,
      passScreenshareGate: () => true,
      buildSelectSourceInfo: (item) => ({ ...item }),
      buildScreenCaptureParams: () => ({ share_window_audio_mute: false }),
      logScreenShareSelectionAccepted() {},
      handleStorageParams() {},
      startScreenShareCapture: (params) => events.push(params.share_window_audio_mute) && succeeds,
      rememberP2PScreenSource() {},
      logScreenShareStartFinished() {},
      completeScreenShareStart: () => events.push('complete'),
      unlockScreenShareStartIfDialogVisible: () => events.push('unlock'),
    };
    const selection = handler.call(picker, { sourceId }, 'window');
    if (dismiss) {
      runInNewContext(`({${model}}}).model.callback(false)`, { e: picker, window: { heyboxWaylandBridge: bridge } });
    }
    if (destroying) {
      runInNewContext(`({${destroy}}).beforeDestroy.call(picker)`, { picker, window: { heyboxWaylandBridge: bridge } });
    }
    if (dismiss || destroying) {
      assert.deepEqual(calls, [['prepare', '131160'], ['cancel']]);
      nativeResult.resolve(null);
    }
    if (leave) await bridge.finishLeave(() => {});
    await selection;
    return { events, calls };
  }

  assert.deepEqual(await select({ sourceId: 12 }), { events: [false, 'complete', 'unlock'], calls: [] });
  assert.deepEqual(await select({ sourceId: 131160, result: null }), {
    events: ['unlock'], calls: [['prepare', '131160']],
  });
  assert.deepEqual(await select({ sourceId: 131160 }), {
    events: [true, 'complete', 'unlock'], calls: [['prepare', '131160']],
  });
  assert.deepEqual(await select({ sourceId: 131160, succeeds: false }), {
    events: [true, 'unlock'], calls: [['prepare', '131160'], ['release', 'session']],
  });
  assert.deepEqual(await select({ sourceId: 131160, dismiss: true }), {
    events: ['unlock'], calls: [['prepare', '131160'], ['cancel']],
  });
  assert.deepEqual(await select({ sourceId: 131160, destroying: true }), {
    events: ['unlock'], calls: [['prepare', '131160'], ['cancel']],
  });
  assert.deepEqual(await select({ sourceId: 131160, leave: true }), {
    events: ['unlock'], calls: [['prepare', '131160'], ['cancel'], ['release', 'session']],
  });
  assert.equal(existsSync(join(output, 'source/preload/heybox-wayland-bridge.cjs')), true);

  const trtc = readFileSync(join(output, TRTC), 'utf8');
  const begin = trtc.indexOf('async startScreenCapture(e,t,i)');
  const end = trtc.indexOf('async refreshScreenCapture', begin);
  const { bridge } = fixture();
  const calls = [];
  const target = { sourceId: 131160, type: 0 };
  await bridge.prepare(target);
  const capture = runInNewContext(`({${trtc.slice(begin, end)}}).startScreenCapture`, {
    window: { heyboxWaylandBridge: bridge, electronAPI: { getProcessPathByWindowID: () => 'normal.exe' } },
    clientLog() {}, c: { Zy: () => -1 }, S: {}, d: {}, p: Object, y: Object, m: Object,
  });
  const cloud = {
    createSubStreamCloud() {}, changeScreenShareProtocol() {}, changeScreenShareEncode() {},
    getTRTCVideoBitrate: () => [0, 0], getTRTCVideoResolution() {},
    startSystemAudioLoopback(path) { calls.push(path); },
    subStreamCloud: {
      selectScreenCaptureTarget() {}, setSubStreamMixVolume() {}, stopSystemAudioLoopback() {},
      startScreenCapture() { calls.push('video'); },
    },
  };
  await capture.call(cloud, null, target, {});
  assert.deepEqual(calls, ['video']);
  await capture.call(cloud, null, { sourceId: 12, type: 0 }, {});
  assert.deepEqual(calls, ['video', 'video', 'normal.exe']);

  const joining = deferred();
  cloud.createSubStreamCloud = () => joining.promise;
  const starting = capture.call(cloud, null, target, {});
  await bridge.finishLeave(() => {});
  joining.resolve();
  await starting;
  assert.deepEqual(calls, ['video', 'video', 'normal.exe']);
});

test('staged RTC leave keeps client teardown and cleans up Wayland without the share context', {
  skip: !process.env.HEYBOX_APP_DIR,
}, async (context) => {
  const output = stageFixture(context);
  const text = readFileSync(join(output, RTC), 'utf8');
  const begin = text.indexOf('async leave(e,t=!1)');
  const end = text.indexOf('async createLocalTrack(e)', begin);

  async function leave({ type, prepared, failStop = false, failLeave = false, bridgeLoaded = true }) {
    const { bridge, calls } = fixture();
    const source = { sourceId: 131160 };
    if (prepared) await bridge.prepare(source);
    const error = new Error('RTC leave failed');
    const methods = runInNewContext(`(class {${text.slice(begin, end)}}).prototype`, {
      window: { client_env: 'electron', heyboxWaylandBridge: bridgeLoaded ? bridge : undefined },
      clientLog() {},
      pe: {
        RtcType: type,
        RtcApi: { stopScreenCapture() {
          calls.push(['stop']);
          if (failStop) throw new Error('SDK stop failed');
        } },
        isRtcConnected: true,
        destroyTrack() {},
        leave() {
          calls.push(['leave']);
          if (failLeave) throw error;
        },
      },
      fe: { A: { leave() {} } },
      _e: { mF() {} },
      ce: { A: { commit() {}, getters: {} } },
    });
    const rtc = Object.assign(Object.create(methods), {
      _screenShareStartContext: null,
      changeBgmState() {},
      execSystemAudioAttenuation() {},
      clearScreenShare() { calls.push(['clear']); },
    });
    const task = rtc.leave(() => calls.push(['callback']));
    if (failLeave) await assert.rejects(task, (actual) => actual === error);
    else await task;
    assert.equal(bridge.hasSession(), false);
    return calls;
  }

  const original = [['leave'], ['clear'], ['callback']];
  const prepared = [['prepare', '131160']];
  const released = [['release', 'session']];
  assert.deepEqual(await leave({ type: 'trtc_electron', bridgeLoaded: false }), original);
  assert.deepEqual(await leave({ type: 'trtc_electron' }), original);
  assert.deepEqual(await leave({ type: 'volc_electron', prepared: true }), [...prepared, ...original, ...released]);
  assert.deepEqual(await leave({ type: 'trtc_electron', prepared: true }), [
    ...prepared, ['stop'], ...original, ...released,
  ]);
  assert.deepEqual(await leave({ type: 'trtc_electron', prepared: true, failLeave: true }), [
    ...prepared, ['stop'], ['leave'], ...released,
  ]);
  context.mock.method(console, 'error', () => {});
  assert.deepEqual(await leave({ type: 'trtc_electron', prepared: true, failStop: true }), [
    ...prepared, ['stop'], ...original, ...released,
  ]);
  assert.equal(console.error.mock.callCount(), 1);
});

test('staged ByteRTC starts full-window capture only for a prepared Wayland source', {
  skip: !process.env.HEYBOX_APP_DIR,
}, async (context) => {
  const output = stageFixture(context);
  const text = readFileSync(join(output, VOLC), 'utf8');
  const begin = text.indexOf('async startScreenCapture(e,t,i)');
  const end = text.indexOf('async refreshScreenCapture', begin);
  const { bridge } = fixture();
  const calls = [];
  const source = { sourceId: 131160, source_info: { region_rect: { width: 800, height: 600 } } };
  const capture = runInNewContext(`(class {${text.slice(begin, end)}}).prototype.startScreenCapture`, {
    window: { heyboxWaylandBridge: bridge },
    clientLog() {},
    u: { A: { beforePublishScreen() {} } },
    o: { A: { getters: { global_av_line_list: [] } } },
    r: { _O: {} },
    R: {},
  });
  function rtc() {
    return {
      configureScreenAudio() {},
      changeScreenShareEncode() {},
      changeScreenShareHDRToSDR() {},
      rtcRoom: { publishScreen: () => 0 },
      engine: {
        setScreenVideoEncoderConfig() {},
        startScreenVideoCapture(info, params) {
          calls.push([info, { ...params.region_rect }]);
          return 0;
        },
      },
    };
  }
  const muted = { share_window_audio_mute: true };
  await capture.call(rtc(), null, source, muted);
  assert.deepEqual(calls[0], [source.source_info, { x: 0, y: 0, width: 800, height: 600 }]);
  await bridge.prepare(source);
  await capture.call(rtc(), null, source, muted);
  assert.deepEqual(calls[1], [source.source_info, { x: 0, y: 0, width: 0, height: 0 }]);
});

test('staged RTC start does not revive sharing after leaving during SDK startup', {
  skip: !process.env.HEYBOX_APP_DIR,
}, async (context) => {
  const output = stageFixture(context);
  const text = readFileSync(join(output, RTC), 'utf8');
  const begin = text.indexOf('async startScreenCapture({channel_id:e,room_id:t}');
  const end = text.indexOf('async stopScreenCapture()', begin);
  const { bridge, calls } = fixture();
  const source = { sourceId: 131160 };
  const enteredSdk = deferred();
  const sdkStart = deferred();
  const start = runInNewContext(`(class {${text.slice(begin, end)}}).prototype.startScreenCapture`, {
    window: { heyboxWaylandBridge: bridge },
    document: { querySelector: () => null },
    clientLog() {},
    Z: { kX() {} },
    he: { RA: {} },
    J: { A: { $emit() {} } },
    ce: { A: { getters: {}, commit: (name) => calls.push([name]), dispatch: (name) => calls.push([name]) } },
    pe: {
      RtcType: 'volc_electron',
      RtcApi: { startScreenCapture() {
        enteredSdk.resolve();
        return sdkStart.promise;
      } },
    },
  });
  const rtc = {
    setting_data: {},
    resetP2PReupgradeBackoff() {},
    cancelCommercialStateReportRetry() {},
    cancelScreenShareReconnectRecovery() {},
    reportScreenShareRole: () => ({ data: { status: 'ok' } }),
    applyP2PFeatureFlag() {},
    changeBgmState() {},
  };
  await bridge.prepare(source);
  const starting = start.call(rtc, { channel_id: 'channel', room_id: 'room' }, source);
  await Promise.race([enteredSdk.promise, starting.then(() => assert.fail('RTC did not start'))]);
  await bridge.finishLeave(() => { rtc._screenShareStartContext = null; });
  sdkStart.resolve();
  assert.equal(await starting, false);
  assert.equal(rtc._screenShareStartContext, null);
  assert.deepEqual(calls, [['prepare', '131160'], ['release', 'session']]);
});
