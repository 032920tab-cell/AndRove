const test = require('node:test');
const assert = require('node:assert/strict');
const vm = require('node:vm');
const fs = require('node:fs');
const flush = () => new Promise(resolve => setImmediate(resolve));

test('focused standard pads send transitions, coalesce axes and release on blur', async () => {
    const surface = Object.assign(new EventTarget(), {
        classList: {toggle() {}}, setAttribute() {}, contains() { return false; },
        blur() { this.dispatchEvent(new Event('blur')); },
    });
    const document = Object.assign(new EventTarget(), {activeElement: surface, visibilityState: 'visible'});
    const intervals = new Map(), requests = [];
    let blocked, deny = false;
    const pad = {mapping:'standard', connected:true, buttons:[], axes:[0,-1,0,0]};
    const sandbox = {
        crypto: require('node:crypto').webcrypto, window: new EventTarget(), document,
        navigator: {getGamepads() {
            if (deny) throw new Error('permission revoked');
            return [null, pad, {mapping:'', connected:true}];
        }},
        AbortController, setTimeout, clearTimeout,
        setInterval(fn, ms) { intervals.set(ms, fn); return ms; },
        clearInterval(ms) { intervals.delete(ms); },
        async fetch(_, opts) {
            const request = JSON.parse(opts.body);
            requests.push(request);
            if (request.events && blocked) await blocked;
            return {ok:true, json:async () => ({ok:true, lease:'test'})};
        }
    };
    vm.runInNewContext(fs.readFileSync(__dirname + '/input.js','utf8'), sandbox);
    const controls = sandbox.createKeyboardControls({surface, label:{}, codes:{}});
    controls.setConnected(true);
    assert.equal(intervals.size, 1);
    surface.dispatchEvent(new Event('focus'));
    await flush();
    const events = () => requests.flatMap(r => r.events || []);
    const poll = () => intervals.get(1000/30)();
    assert.deepEqual(events(), [
        {input_type:'Gamepad2',phase:'connect'},
        {input_type:'Gamepad2',phase:'change',key_code:'Thumbstick1',position:[0,1,0]}
    ]);
    let unblock;
    blocked = new Promise(resolve => { unblock = resolve; });
    pad.buttons[7] = {value:1};
    poll();
    for (let i = 1; i <= 100; i++) { pad.axes[0] = i/100; poll(); }
    pad.buttons[7].value = 0;
    poll();
    unblock();
    await flush();
    assert.deepEqual(events().slice(2).map(e => [e.key_code,e.phase]),[
        ['ButtonR2','begin'],['Thumbstick1','change'],['ButtonR2','end']
    ]);
    assert.equal(events()[3].position[0],1);
    blocked = new Promise(resolve => { unblock = resolve; });
    pad.buttons[0] = {pressed:true};
    poll();
    const previous = requests.length;
    surface.blur();
    surface.dispatchEvent(new Event('focus'));
    unblock();
    await flush();
    assert.deepEqual(requests.slice(previous,previous+2).map(r => r.action),['release','attach']);
    assert.equal(events().at(-2).key_code,'ButtonA');
    pad.connected = false;
    poll();
    await flush();
    assert.equal(events().at(-1).phase,'disconnect');
    pad.connected = true;
    poll();
    await flush();
    deny = true;
    poll();
    await flush();
    assert.equal(events().at(-1).phase,'disconnect');
    surface.blur();
    await flush();
    assert.equal(requests.at(-1).action,'release');
    controls.destroy();
    assert.equal(intervals.size,0);
});
