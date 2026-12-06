'use strict';

const { createHash } = require('node:crypto');
const { mkdirSync, readFileSync, writeFileSync } = require('node:fs');
const { dirname, join } = require('node:path');
const { Script } = require('node:vm');

const PICKER = 'webapp/js/7186.38a0efa468bd7118.js';
const RTC = 'webapp/js/index.df7fc5cd3be1b9f2.js';
const TRTC = 'webapp/js/8564.1d09128e94c9ceab.js';
const VOLC = 'webapp/js/3255.4ce69b18f019f208.js';
const PRELOAD = 'source/preload/index.js';
const HELPER = 'source/preload/heybox-wayland-bridge.cjs';

const PROFILES = {
  [PICKER]: 'b26bf92810fcc6b18b9b2ea84e275a391bb8ef7d9a118b1f131a272373ac6e23',
  [RTC]: '4bf0440a96ff12aaa04645c282750941aca6f779eb3bd05e3b83f6cf05025874',
  [TRTC]: '18807c9c36ec9d8c06ce6add1f1863ff226e0d2a9e5a74be8f5e8459fbf7ec06',
  [VOLC]: '0ddc5a1c32eb2458ab14dc426fd81376785f7ede837e15f2809282c5fbe6cb32',
  [PRELOAD]: '7637308544787777b03a7995be1a06fc8780b70d38a10abc96b2afc3907bffba',
};

function replaceOnce(text, anchor, replacement) {
  const position = text.indexOf(anchor);
  if (position < 0 || text.indexOf(anchor, position + anchor.length) !== -1) {
    throw new Error(`Missing or ambiguous anchor: ${anchor}`);
  }
  return text.slice(0, position) + replacement + text.slice(position + anchor.length);
}

function patchPicker(text) {
  text = replaceOnce(text, 'value:e.show,callback:function(t){e.show=t},expression:"show"',
    'value:e.show,callback:function(t){if(!t)window.heyboxWaylandBridge?.cancelPrepare(e);e.show=t},expression:"show"');
  text = replaceOnce(text, 'beforeDestroy(){this.sourceListRequestId+=1}',
    'beforeDestroy(){window.heyboxWaylandBridge?.cancelPrepare(this);this.sourceListRequestId+=1}');
  text = replaceOnce(text, 'const[i=[],s=[]]=t||[];',
    'const[i=[],windows=[]]=t||[],s=window.heyboxWaylandBridge?.includeWindowSource(windows,this.$rtc.RtcType)??windows;');
  text = replaceOnce(text, 'try{const t=await this.$rtc.getScreenCaptureSourcePreview(a,{withIcon:r});', [
    'if(r&&window.heyboxWaylandBridge?.isBridgeSource(a,"window"))continue;',
    'try{const t=await this.$rtc.getScreenCaptureSourcePreview(a,{withIcon:r});',
  ].join(''));
  text = replaceOnce(text, '...this.shareWindowList.map(e=>({name:e.sourceName',
    '...this.shareWindowList.filter(e=>!window.heyboxWaylandBridge?.isBridgeSource(e,"window")).map(e=>({name:e.sourceName');
  text = replaceOnce(text, 'attrs:{item:i,type:"window"}', [
    'attrs:{item:window.heyboxWaylandBridge?.label(i)?',
    '{...i,sourceName:window.heyboxWaylandBridge.label(i)}:i,type:"window"}',
  ].join(''));
  const start = 'try{const a=this.startScreenShareCapture(s);';
  text = replaceOnce(text, start, [
    'const bridge=window.heyboxWaylandBridge,source=this.selectSourceInfo,request=this.sourceListRequestId;',
    'const transfer=bridge?.isBridgeSource(source,t);let started=false;try{',
    'if(this.isEdit&&(transfer||bridge?.hasSession())){',
    'this.$toast.error("请先停止共享，再重新选择 Wayland 窗口");return}',
    'if(transfer){try{if(!await bridge.prepare(source,this))return}',
    'catch(error){clientLog("[Wayland bridge] prepare failed",String(error));',
    'if(this.show&&request===this.sourceListRequestId)this.$toast.error("无法启动 Wayland 窗口共享");return}',
    'if(!bridge.canStart(source)||!this.show||request!==this.sourceListRequestId)return;s.share_window_audio_mute=true}',
    'const a=this.startScreenShareCapture(s);',
  ].join(''));
  text = replaceOnce(text, 'if(this.logScreenShareStartFinished(e,t,r,i),!1===r)return;this.completeScreenShareStart()',
    'if(this.logScreenShareStartFinished(e,t,r,i),!1===r)return;started=true;this.completeScreenShareStart()');
  return replaceOnce(text, 'finally{this.unlockScreenShareStartIfDialogVisible()}', [
    'finally{try{if(transfer&&!started)await bridge.release(source)}',
    'catch(error){clientLog("[Wayland bridge] cleanup failed",String(error))}',
    'finally{this.unlockScreenShareStartIfDialogVisible()}}',
  ].join(''));
}

function patchRtc(text) {
  const leave = 'const i=(this._rtcOperationTail||Promise.resolve()).then(()=>this._leave(e,t),()=>this._leave(e,t));';
  text = replaceOnce(text, leave, [
    'const leave=()=>{const bridge=window.heyboxWaylandBridge;',
    'return bridge?bridge.finishLeave(()=>this._leave(e,t),',
    'pe.RtcType==="trtc_electron"?()=>pe.RtcApi?.stopScreenCapture():void 0):this._leave(e,t)};',
    'const i=(this._rtcOperationTail||Promise.resolve()).then(leave,leave);',
  ].join(''));
  text = replaceOnce(text, 'this._startScreenCaptureLock=!0,clientLog("[Screen share start] accepted",d);', [
    'const bridge=window.heyboxWaylandBridge,transfer=bridge?.isPrepared(i),allowed=()=>!transfer||bridge.canStart(i);',
    'if(!allowed())return !1;',
    'if(transfer&&!["trtc_electron","volc_electron"].includes(pe.RtcType))',
    'return clientLog("[Wayland bridge] unsupported RTC line"),!1;',
    'this._startScreenCaptureLock=!0,clientLog("[Screen share start] accepted",d);',
  ].join(''));
  const start = 'this._screenShareStartContext={data:i,params:{...n}};try{{let e=await pe.RtcApi.startScreenCapture(l,i,n);';
  text = replaceOnce(text, start, [
    'if(!allowed())return !1;this._screenShareStartContext={data:i,params:{...n}};',
    'try{{let e=await pe.RtcApi.startScreenCapture(l,i,n);if(!allowed())return !1;',
  ].join(''));
  text = replaceOnce(text, 'ce.A.dispatch("SET_SCREEN_SHARE_USER_LIST",{type:"add",data:{user_id:r,channel_id:e,is_me:!0}});', [
    'if(!allowed())return !1;',
    'ce.A.dispatch("SET_SCREEN_SHARE_USER_LIST",{type:"add",data:{user_id:r,channel_id:e,is_me:!0}});',
  ].join(''));
  text = replaceOnce(text, '}catch(h){return clientLog("[Screen share start] failed",', [
    '}catch(h){if(!allowed())return !1;return clientLog("[Screen share start] failed",',
  ].join(''));
  text = replaceOnce(text, 'async startP2PSharerUpgrade(e){', [
    'async startP2PSharerUpgrade(e){',
    'if(window.heyboxWaylandBridge?.isPrepared(this._screenShareStartContext?.data))return;',
  ].join(''));
  return replaceOnce(text, 'await pe.RtcApi.stopScreenCapture(),this._screenShareStartContext=null', [
    'await(window.heyboxWaylandBridge?',
    'window.heyboxWaylandBridge.finishStop(this._screenShareStartContext?.data,()=>pe.RtcApi.stopScreenCapture()):',
    'pe.RtcApi.stopScreenCapture()),this._screenShareStartContext=null',
  ].join(''));
}

function patchPreload(text) {
  const anchor = "const path = require('path')\r\n";
  return replaceOnce(text, anchor + "const uuidv4 = require('uuid').v4;", [
    anchor.trimEnd(),
    'if (process.isMainFrame && process.platform === "win32" && process.arch === "x64") {',
    '  const addon = path.join(__dirname, "../../addon/heybox_screenshare_bridge.node")',
    '  if (fs.existsSync(addon)) {',
    '    try {',
    '      const native = require(addon)',
    '      window.heyboxWaylandBridge = require("./heybox-wayland-bridge.cjs").createBridge(native)',
    '    } catch (error) {',
    '      console.error("[Wayland bridge] preload failed", error)',
    '    }',
    '  }',
    '}',
    "const uuidv4 = require('uuid').v4;",
  ].join('\r\n'));
}

function patchTrtc(text) {
  const start = 'const a=new p(!0,r,!0,0,0,!1);await this.createSubStreamCloud("screenshare"),this.changeScreenShareProtocol(';
  text = replaceOnce(text, start, [
    'const bridge=window.heyboxWaylandBridge,transfer=bridge?.isPrepared(t);',
    'const a=new p(!0,!transfer&&r,!0,0,0,!1);',
    'await this.createSubStreamCloud("screenshare");if(transfer&&!bridge.canStart(t))return o;',
    'this.changeScreenShareProtocol(',
  ].join(''));
  return replaceOnce(text, 'this.subStreamCloud.setSubStreamMixVolume(50);let h=null;', [
    'this.subStreamCloud.setSubStreamMixVolume(50);',
    'if(transfer)return o;',
    'let h=null;',
  ].join(''));
}

function patchVolc(text) {
  const region = '{height:t.source_info.region_rect.height,width:t.source_info.region_rect.width,x:0,y:0}';
  const start = 'this.engine.startScreenVideoCapture(t.source_info,{region_rect:';
  return replaceOnce(text, start + region, [
    start,
    'window.heyboxWaylandBridge?.isPrepared(t)?{x:0,y:0,width:0,height:0}:',
    region,
  ].join(''));
}

function stage(app, output) {
  const transforms = { [PICKER]: patchPicker, [RTC]: patchRtc, [TRTC]: patchTrtc, [VOLC]: patchVolc, [PRELOAD]: patchPreload };
  const files = Object.entries(PROFILES).map(([path, hash]) => {
    const input = readFileSync(join(app, path));
    const actual = createHash('sha256').update(input).digest('hex');
    if (actual !== hash) throw new Error(`${path}: unsupported input (SHA-256 ${actual})`);
    return [path, transforms[path](input.toString('utf8'))];
  });
  files.push([HELPER, readFileSync(join(__dirname, 'renderer-bridge.cjs'), 'utf8')]);
  for (const [path, text] of files) new Script(text, { filename: path });
  mkdirSync(output);
  for (const [path, text] of files) {
    const target = join(output, path);
    mkdirSync(dirname(target), { recursive: true });
    writeFileSync(target, text, { flag: 'wx' });
  }
}

if (require.main === module) {
  try {
    const [app, output, extra] = process.argv.slice(2);
    if (!app || !output || extra !== undefined) throw new Error('Usage: npm run patch -- APP_DIR NEW_OUTPUT_DIR');
    stage(app, output);
    console.log(`Staged frontend patch in ${output}; source files unchanged.`);
  } catch (error) {
    console.error(error.message);
    process.exitCode = 1;
  }
}

module.exports = { stage, PICKER, RTC, PRELOAD, TRTC, VOLC };
