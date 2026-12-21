// Test-only hook/JSX adapters exercise the actual button closure without IPC.
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const vm = require('node:vm');
const test = require('node:test');
const ts = require('typescript');

function load(relative, imports = {}) {
  const filename = path.join(__dirname, '..', 'src', relative);
  const source = ts.transpileModule(fs.readFileSync(filename, 'utf8'), {
    fileName: filename,
    compilerOptions: { module: ts.ModuleKind.CommonJS, jsx: ts.JsxEmit.ReactJSX },
  }).outputText;
  const exports = {};
  vm.runInNewContext(source, {
    exports,
    require(name) {
      if (!(name in imports)) throw new Error(`Unexpected test import: ${name}`);
      return imports[name];
    },
  }, { filename });
  return exports;
}

for (const existingGrant of [false, true]) {
  test(`daily enable uses selected-node policy with existing Grant=${existingGrant}`, async () => {
    const calls = [];
    const copy = load('copy.ts').t('zh');
    const node = {
      egress_id: 'home-egress', provider_device_id: 'home-device',
      advertisement: { body: { display_name: 'Home Studio', generation: 2,
        route_scope: { full_ipv4: true, full_ipv6: false, prefixes: [] },
        capabilities: { data_plane_ready: true, egress: { interface: 'en1' } },
        dns_servers: ['223.5.5.5'],
      } }, availability: 'data_plane_ready',
    };
    const grant = { grant_id: 'old-bounded-grant', egress_id: node.egress_id,
      consumer_device_id: 'company-device', status: 'active',
      grant: { body: { route_scope: { full_ipv4: false, prefixes: [{ address: '1.1.1.1', prefix_len: 32 }] } } },
    };
    const view = { local_device_id: 'company-device', nodes: [node],
      session: { state: 'stopped' }, grants: existingGrant ? [grant] : [],
      applications: [], physical_interfaces: [], limitations: [],
      data_plane_state: 'ready', provider_enabled: false,
    };
    const states = ['network-1', view, null, null, '', '', '', 0, null];
    let hook = 0;
    const jsx = (type, props) => ({ type, props });
    const api = new Proxy({}, { get: (_, operation) => async (...args) => {
      calls.push({ operation, args }); return view;
    } });
    const { ExitPage } = load('ExitPage.tsx', {
      react: { useEffect() {}, useRef: value => ({ current: value }), useState: () => [states[hook++], () => {}] },
      'react/jsx-runtime': { jsx, jsxs: jsx, Fragment: 'Fragment' },
      './api': { api }, './format': { errorText: String, formatTime: String, shortId: String },
      './ui': Object.fromEntries(['Badge', 'Card', 'Field', 'Modal', 'ReadField', 'Toggle'].map(name => [name, name])),
    });
    const tree = ExitPage({ snapshot: { networks: [{ network_id: 'network-1', name: 'test' }], session: { state: 'connected' } }, copy, notify() {}, onChanged() {} });
    const buttons = [];
    function visit(element) {
      if (!element || typeof element !== 'object') return;
      if (Array.isArray(element)) return element.forEach(visit);
      if (element.type === 'button' && element.props.children === copy.exit.enableConsumer) buttons.push(element);
      visit(element.props?.children);
    }
    visit(tree);
    assert.equal(buttons.length, 1, 'fixture must render the real enable button');
    assert.equal(buttons[0].props.disabled, false);
    buttons[0].props.onClick();
    await Promise.resolve();
    assert.equal(calls.length, 1);
    assert.deepEqual(JSON.parse(JSON.stringify(calls[0])), {
      operation: 'exitSessionEnable', args: ['network-1', node.egress_id],
    }, 'a stored Grant must not bypass current offer and stop-intent checks');
  });
}

for (const busy of [null, 'consumer-enable']) {
  test(`local restore remains accessible without Controller data, busy=${busy}`, async () => {
    const calls = [];
    const copy = load('copy.ts').t('zh');
    const states = ['network-1', null, new Error('Controller unavailable'), busy, '', '', '', 0, null];
    let hook = 0;
    const jsx = (type, props) => ({ type, props });
    const { ExitPage } = load('ExitPage.tsx', {
      react: { useEffect() {}, useRef: value => ({ current: value }), useState: () => [states[hook++], () => {}] },
      'react/jsx-runtime': { jsx, jsxs: jsx, Fragment: 'Fragment' },
      './api': { api: { exitSessionStop: async network => {
        calls.push(network);
        throw new Error('local cleanup completed; remote revocation unavailable');
      } } },
      './format': { errorText: String, formatTime: String, shortId: String },
      './ui': Object.fromEntries(['Badge', 'Card', 'Field', 'Modal', 'ReadField', 'Toggle'].map(name => [name, name])),
    });
    const tree = ExitPage({ snapshot: { networks: [{ network_id: 'network-1', name: 'test' }], session: { state: 'disconnected' } }, copy, notify() {}, onChanged() {} });
    const buttons = [];
    function visit(element) {
      if (!element || typeof element !== 'object') return;
      if (Array.isArray(element)) return element.forEach(visit);
      if (element.type === 'button' && element.props.children === copy.exit.stopToRestore) buttons.push(element);
      visit(element.props?.children);
    }
    visit(tree);
    assert.equal(buttons.length, 1, 'offline page must expose local route/DNS restoration');
    assert.equal(buttons[0].props.disabled, false, 'a pending enable must not prevent explicit Stop');
    buttons[0].props.onClick();
    await Promise.resolve();
    assert.deepEqual(calls, ['network-1']);
  });
}

test('late enable completion cannot overwrite a newer explicit Stop result', async () => {
  const copy = load('copy.ts').t('zh');
  const node = { egress_id: 'home-egress', provider_device_id: 'home-device',
    advertisement: { body: { display_name: 'Home', route_scope: { prefixes: [] }, capabilities: { data_plane_ready: true }, dns_servers: [] } }, availability: 'data_plane_ready' };
  const view = { local_device_id: 'company-device', nodes: [node], session: { state: 'stopped' }, grants: [], applications: [], physical_interfaces: [], limitations: [], data_plane_state: 'ready' };
  const states = ['network-1', view, new Error('Controller unavailable'), null, '', '', '', 0, null];
  const updates = [];
  const notifications = [];
  let hook = 0;
  let finishEnable;
  const enable = new Promise(resolve => { finishEnable = resolve; });
  const jsx = (type, props) => ({ type, props });
  const { ExitPage } = load('ExitPage.tsx', {
    react: { useEffect() {}, useRef: value => ({ current: value }), useState: () => {
      const index = hook++;
      return [states[index], value => { if (index === 1) updates.push(value); }];
    } },
    'react/jsx-runtime': { jsx, jsxs: jsx, Fragment: 'Fragment' },
    './api': { api: { exitSessionEnable: () => enable, exitSessionStop: async () => view } },
    './format': { errorText: String, formatTime: String, shortId: String },
    './ui': Object.fromEntries(['Badge', 'Card', 'Field', 'Modal', 'ReadField', 'Toggle'].map(name => [name, name])),
  });
  const tree = ExitPage({ snapshot: { networks: [{ network_id: 'network-1', name: 'test' }], session: { state: 'connected' } }, copy, notify: message => notifications.push(message), onChanged() {} });
  const buttons = [];
  function visit(element) {
    if (!element || typeof element !== 'object') return;
    if (Array.isArray(element)) return element.forEach(visit);
    if (element.type === 'button') buttons.push(element);
    visit(element.props?.children);
  }
  visit(tree);
  buttons.find(button => button.props.children === copy.exit.enableConsumer).props.onClick();
  buttons.find(button => button.props.children === copy.exit.stopToRestore).props.onClick();
  await Promise.resolve();
  finishEnable({ ...view, session: { state: 'active' } });
  await Promise.resolve();
  await Promise.resolve();
  assert.deepEqual(updates.map(next => next.session.state), ['stopped'], 'late enable receipt must not replace explicit Stop');
  assert.deepEqual(notifications, [copy.exit.sessionStopped]);
});
