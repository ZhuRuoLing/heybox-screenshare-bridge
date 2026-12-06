'use strict';

const TITLE = '共享 Wayland 窗口…';
const WINDOW_TITLE = 'Heybox Screenshare Bridge';
const TRTC_WINDOW = 0;
const BYTERTC_WINDOW = 1;
const BRIDGE_SOURCE = Symbol('Wayland bridge source');

function hwnd(value) {
  const text = String(value ?? '');
  return /^[1-9][0-9]*$/.test(text) ? text : null;
}

function createBridge(native) {
  let active;
  let pending;
  let leaving = false;

  const matches = (source, type) => {
    const id = type === 'window' && hwnd(source?.sourceId);
    return Boolean(id && id === hwnd(native.getTargetHwnd()));
  };
  const isBridgeSource = (source, type) => type === 'window' && (source?.[BRIDGE_SOURCE] === true || matches(source, type));

  const sessionFor = (source) => active?.source === source ? active : undefined;
  const isPrepared = (source) => Boolean(active && active.source === source && !active.releasing);

  async function release(session) {
    if (!session) return;
    session.releasing ??= (async () => {
      try {
        await native.release(session.token);
      } finally {
        if (active === session) active = undefined;
      }
    })();
    await session.releasing;
  }

  async function releaseQuietly(session) {
    try {
      await release(session);
    } catch (error) {
      console.error('[Wayland bridge] cleanup failed', error);
    }
  }

  function stopSession(session, stop) {
    if (!session) return stop();
    session.stopping ??= Promise.resolve().then(stop);
    return session.stopping;
  }

  async function finish(session, operation) {
    try {
      return await operation();
    } finally {
      await releaseQuietly(session);
    }
  }

  function cancel(request) {
    if (!request || request.cancelled) return;
    request.cancelled = true;
    request.native.cancel();
  }

  async function finishPrepare(source, id, request) {
    try {
      const result = await request.native.promise;
      if (result === null) return null;
      const { width, height, token } = result;
      if (token == null) throw new Error('Wayland bridge returned no session token');
      if (request.cancelled) {
        await releaseQuietly({ token });
        return null;
      }
      if (![width, height].every((size) => Number.isInteger(size) && size > 0 && size <= 0x7fffffff)
          || id !== hwnd(native.getTargetHwnd())) {
        await native.release(token);
        throw new Error('Wayland bridge returned invalid window geometry or a stale HWND');
      }
      if (source.source_info) {
        source.source_info = {
          ...source.source_info,
          region_rect: { ...source.source_info.region_rect, width, height },
        };
      } else {
        Object.assign(source, { width, height });
      }
      active = { source, token };
      return source;
    } finally {
      pending = undefined;
    }
  }

  return Object.freeze({
    includeWindowSource(windows, rtcType) {
      if (rtcType !== 'trtc_electron' && rtcType !== 'volc_electron') return windows;
      const id = hwnd(native.getTargetHwnd());
      if (!id || windows.some((source) => hwnd(source?.sourceId) === id)) return windows;
      const card = { [BRIDGE_SOURCE]: true, sourceId: id, sourceName: WINDOW_TITLE };
      if (rtcType === 'trtc_electron') {
        return [...windows, { ...card, type: TRTC_WINDOW, isMinimizeWindow: false }];
      }
      const sourceId = Number(id);
      if (!Number.isSafeInteger(sourceId)) return windows;
      const source_info = {
        type: BYTERTC_WINDOW,
        source_id: sourceId,
        source_name: WINDOW_TITLE,
        application: '',
        pid: process.pid,
        primary_monitor: false,
        region_rect: { x: 0, y: 0, width: 0, height: 0 },
      };
      return [...windows, { ...card, sourceId, source_info }];
    },
    label(source) {
      return isBridgeSource(source, 'window') ? TITLE : undefined;
    },
    isBridgeSource,
    isPrepared,
    canStart: (source) => !leaving && isPrepared(source) && !active.stopping,
    hasSession: () => pending !== undefined || active !== undefined,
    async prepare(source, owner) {
      if (leaving) return null;
      if (pending || active) throw new Error('Wayland bridge session already in progress');
      if (!matches(source, 'window')) return null;
      const id = hwnd(source.sourceId);
      const request = { owner, cancelled: false, native: native.prepare(id) };
      pending = request;
      request.done = finishPrepare(source, id, request);
      return request.done;
    },
    cancelPrepare(owner) {
      if (pending?.owner === owner) cancel(pending);
    },
    finishStop(source, stop) {
      const session = sessionFor(source);
      return finish(session, () => stopSession(session, stop));
    },
    async finishLeave(leave, stop) {
      leaving = true;
      const request = pending;
      const session = active;
      try {
        if (request) {
          try {
            cancel(request);
          } catch (error) {
            console.error('[Wayland bridge] cancel during leave failed', error);
          }
          try {
            await request.done;
          } catch (error) {
            console.error('[Wayland bridge] pending prepare during leave failed', error);
          }
        }
        try {
          if (session?.stopping) await session.stopping;
          else if (stop && session && !session.releasing) await stopSession(session, stop);
        } catch (error) {
          console.error('[Wayland bridge] SDK stop during leave failed', error);
        }
        return await leave();
      } finally {
        await releaseQuietly(session);
        leaving = false;
      }
    },
    release: (source) => release(sessionFor(source)),
  });
}

module.exports = { createBridge };
