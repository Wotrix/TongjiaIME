// Exercise the actual settings handlers without a live feed or an installation.
const assert = require('node:assert/strict');
const fs = require('node:fs');
const vm = require('node:vm');
const path = require('node:path');
const html = fs.readFileSync(path.join(__dirname, '../../crates/tj-settings/ui/index.html'), 'utf8');
const start = html.indexOf('  function formatAppVersion(');
const end = html.indexOf('  function renderUpdatesTab()', start);
assert.ok(start > 0 && end > start);

async function exercise() {
  const elements = new Map(), calls = [], closed = [];
  const $ = id => {
    if (!elements.has(id)) elements.set(id, {
      showModal() { this.open = true; }, close() { this.open = false; },
      removeAttribute(attr) { delete this[attr]; },
      classList: { contains: () => false },
    });
    return elements.get(id);
  };
  let tick, finish, progress, later;
  const context = vm.createContext({
    $, TONGJIA_LOGO_SVG: () => '', postWindowCmd: cmd => closed.push(cmd),
    setInterval(fn) { tick = fn; return 11; }, clearInterval() { tick = null; },
    setTimeout(fn) { later = fn; },
    state: {data: {prefs: {auto_update: true}}},
    rpc: async (name, payload) => {
      if (name === 'check_for_updates')
        return {ok: true, status: 'available', version: '1.0.1-beta.5'};
      if (name === 'update_progress') return progress;
      if (name === 'cancel_update') {
        finish({ok: false, reason: 'cancelled_download'});
        return {ok: true};
      }
      assert.equal(name, 'install_update');
      assert.equal(payload.version, '1.0.1-beta.5');
      calls.push(name);
      return new Promise(resolve => {finish = resolve;});
    },
  });
  vm.runInContext(html.slice(start, end), context);
  const primary = $('#updateInstall'), secondary = $('#updateLater'), dialog = $('#updateDialog');
  await context.checkRelease(true);
  assert.equal(primary.textContent, '立即更新');
  secondary.onclick();
  assert.equal(calls.length, 0);
  await context.checkRelease(false);
  const task = primary.onclick();
  await primary.onclick();
  assert.equal(calls.length, 1);
  progress = {percent: 47};
  await tick();
  assert.equal($('#updateMeter').value, 47);
  await secondary.onclick();
  await task;
  assert.equal(dialog.open, false);
  await context.checkRelease(false);
  for (const reason of ['download', 'cancelled', 'activation']) {
    const retry = primary.onclick();
    progress = {percent: 100, installing: true};
    await tick();
    assert.equal($('#updateTitle').textContent, '正在安装更新');
    finish({ok: false, reason});
    await retry;
    assert.equal(closed.length, 0);
    assert.equal(dialog.open, true);
    assert.equal(primary.disabled, false);
    assert.equal(primary.textContent, reason === 'cancelled' ? '继续安装' : '重试');
  }
  const installing = primary.onclick();
  finish({ok: true, installed: true});
  await installing;
  assert.equal($('#updateTitle').textContent, '更新完成');
  assert.equal(closed.length, 0);
  later();
  assert.deepEqual(closed, ['close']);
  console.log('Update prompt, defer, click guard, progress, cancel, retry and success passed');
}
exercise().catch(error => {console.error(error); process.exitCode = 1;});
