// 從公開網址截報告與簡報用的畫面，輸出 shot_<鍵>.png 與 shots-meta.json。只送 GET，不按任何控制按鈕。
// 用法（在有 playwright-core 的資料夾執行，或設 NODE_PATH 指到它的 node_modules）：
//   node tools/report/capture_shots.js --out <輸出資料夾> [--base https://網址] [--only 鍵,鍵] [--scale 2]
// 輸出資料夾沒給就寫到 docs/presentation/private/figures（已 gitignore）。需要本機的 Chrome（channel: 'chrome'）。
// 能自動截的鍵：dash_desktop、dash_mobile、map_west_left、map_west_through、dash_exp、dash_perf、lab_overview、lab_compare
// 另外三個鍵要明確用 --only 指定才會跑，因為要連本機的 controller 與 Jaeger：
//   admin（--local 本機 controller 網址，例 http://localhost:8787，只開 /admin、不按任何按鈕）
//   jaeger_trace（--jaeger 本機 Jaeger 網址，例 http://localhost:16686，只讀）
//   devtools_h3（連 --base 的網址重新整理 5 次，用 CDP 與 Performance API 記各請求的協定，寫成 h3-meta.json，
//     表格圖由 build_figures.py 的 fig_h3 畫成 shot_devtools_h3.png；不是開發者工具截圖）
// 這三個鍵的紀錄寫到 shots-meta-local.json，不動 shots-meta.json。
// 其他鍵（dash_before_after 要切換配置、demo_video）要人工，見 figures-todo.md。
const fs = require('fs');
const path = require('path');
const { chromium } = require('playwright-core');

const argv = process.argv.slice(2);
const opt = (name, def) => { const i = argv.indexOf('--' + name); return i >= 0 ? argv[i + 1] : def; };
const BASE = opt('base', 'https://traffic.kbs0830.com').replace(/\/$/, '');
const OUT = path.resolve(opt('out', path.join(__dirname, '..', '..', 'docs', 'presentation', 'private', 'figures')));
const SCALE = Number(opt('scale', '2'));
const ONLY = opt('only', '') ? opt('only', '').split(',') : null;
fs.mkdirSync(OUT, { recursive: true });
const want = (k) => !ONLY || ONLY.includes(k);
const wantOnly = (k) => !!ONLY && ONLY.includes(k); // 要明確指定才跑
const LOCAL = opt('local', '').replace(/\/$/, '');
const JAEGER = opt('jaeger', '').replace(/\/$/, '');
const LOCAL_KEYS = ['admin', 'jaeger_trace', 'devtools_h3'];
const ONLY_LOCAL = !!ONLY && ONLY.every((k) => LOCAL_KEYS.includes(k));

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const getState = (p) => p.evaluate(() => fetch('/api/state').then((r) => r.json()).then((j) => j.state));

// 等西側路口的信號進入指定時相（phase 是時相序號；左轉專用在 geometry 裡 key 為 left）
async function waitPhase(p, wantKey, minRemain, timeoutMs) {
  const t0 = Date.now();
  while (Date.now() - t0 < timeoutMs) {
    const st = await getState(p);
    const w = st.intersections.find((x) => x.junction === 'w');
    const key = w.phases[w.signal.phase] && w.phases[w.signal.phase].key;
    if (w.signal.state === 'green' && key === wantKey && w.signal.remaining >= minRemain) return { st, key };
    await sleep(120);
  }
  return null;
}

(async () => {
  const browser = await chromium.launch({ channel: 'chrome', headless: true });
  const meta = { date: new Date().toISOString().slice(0, 10), browser: 'Chrome ' + browser.version() + '（headless，playwright-core）', shots: {} };
  const newPage = async (w, h, scale) => {
    const ctx = await browser.newContext({ viewport: { width: w, height: h }, deviceScaleFactor: scale });
    const p = await ctx.newPage();
    await p.route('**/cdn-cgi/**', (r) => r.abort()); // Cloudflare 的分析信標是 POST，擋掉，確保只送 GET
    const bad = [];
    p.on('request', (r) => { if (r.method() !== 'GET' && r.method() !== 'HEAD') bad.push(r.method() + ' ' + r.url()); });
    p.on('pageerror', (e) => meta.pageerrors = (meta.pageerrors || []).concat(String(e).slice(0, 120)));
    p._bad = bad;
    return p;
  };
  const save = async (k, target, extra) => {
    const f = path.join(OUT, `shot_${k}.png`);
    await target.screenshot({ path: f });
    meta.shots[k] = Object.assign({ file: path.basename(f) }, extra || {});
    console.log('截好', k);
  };

  // ---- 桌機首屏（也是簡報 dash-after.webp 的來源，--scale 1 時 1440x900）----
  if (want('dash_desktop') || want('dash_perf') || want('dash_exp') || want('map_west_left') || want('map_west_through')) {
    const p = await newPage(1440, 900, SCALE);
    await p.goto(BASE + '/'); await sleep(9000);
    if (want('dash_desktop')) {
      const st = await getState(p);
      const perf = await p.evaluate(() => {
        const sec = document.querySelector('section[aria-label="資料怎麼來的"]');
        return sec ? sec.innerText.replace(/\n+/g, ' | ') : null;
      });
      await save('dash_desktop', p, { viewport: '1440x900', speed: st.speed, layout: st.layout, mode: st.mode, perf_row: perf });
    }
    if (want('dash_perf')) {
      await sleep(3000);
      const sec = p.locator('section[aria-label="資料怎麼來的"]');
      await sec.scrollIntoViewIfNeeded();
      await sleep(2500); // 讓幀率與推播延遲穩定
      const perf = await sec.innerText();
      await save('dash_perf', sec, { perf_row: perf.replace(/\n+/g, ' | ') });
    }
    if (want('dash_exp')) {
      const h = p.getByRole('heading', { name: '實驗結果' }).first();
      await h.scrollIntoViewIfNeeded();
      await p.evaluate(() => window.scrollBy(0, -20));
      await sleep(800);
      await save('dash_exp', p, { note: '往下捲到「實驗結果」' });
    }
    if (want('map_west_left') || want('map_west_through')) {
      await p.evaluate(() => window.scrollTo(0, 0));
      await p.getByRole('button', { name: '西側路口' }).first().click(); // 只切換畫面視角，不送請求
      await sleep(1500);
      const canvas = p.locator('canvas').first();
      for (const [k, phase, minRemain] of [['map_west_left', 'left', 9], ['map_west_through', 'main', 7]]) {
        if (!want(k)) continue;
        const r = await waitPhase(p, phase, minRemain, 150000);
        if (!r) { console.log('等不到時相', phase); continue; }
        await sleep(600);
        const st = await getState(p);
        const w = st.intersections.find((x) => x.junction === 'w');
        await save(k, canvas, { phase_at_shot: w.phases[w.signal.phase].label, state: w.signal.state, remaining_s: w.signal.remaining, layout: st.layout, speed: st.speed });
      }
    }
    if (p._bad.length) console.log('非 GET 請求：', p._bad);
    meta.nonGet = (meta.nonGet || []).concat(p._bad);
    await p.context().close();
  }

  // ---- 手機首屏 ----
  if (want('dash_mobile')) {
    const p = await newPage(375, 812, SCALE);
    await p.goto(BASE + '/'); await sleep(9000);
    const st = await getState(p);
    const sx = await p.evaluate(() => document.documentElement.scrollWidth);
    await save('dash_mobile', p, { viewport: '375x812', speed: st.speed, scrollWidth: sx });
    meta.nonGet = (meta.nonGet || []).concat(p._bad);
    await p.context().close();
  }

  // ---- 路口實驗室（純前端模擬，沒有 POST）----
  if (want('lab_overview') || want('lab_compare')) {
    const p = await newPage(1440, 900, SCALE);
    await p.goto(BASE + '/#/lab'); await sleep(6000);
    if (want('lab_overview')) {
      const preset = p.getByRole('button', { name: /中正路交流道：現況 對 分流時相/ }).first();
      if (await preset.count()) { await preset.click(); } // 只選比較組，純前端（模擬在瀏覽器裡跑）
      await p.getByRole('button', { name: '16×' }).first().click(); // 只加快瀏覽器內的模擬
      await sleep(14000);
      await save('lab_overview', p, { note: '選「中正路交流道：現況 對 分流時相」跑了幾秒' });
    }
    if (want('lab_compare')) {
      // 通用「結論」區塊已刪（12-17），改截目前這一題的即時比較表與「到目前為止」那一句
      await sleep(20000);
      const h = p.getByText(/到目前為止/).first();
      if (await h.count()) { await h.scrollIntoViewIfNeeded(); }
      await sleep(1200);
      await save('lab_compare', p, { note: '路口實驗室目前這一題的即時比較表與「到目前為止」結論句' });
    }
    meta.nonGet = (meta.nonGet || []).concat(p._bad);
    await p.context().close();
  }

  // ---- 後台、Jaeger、h3 實測（明確指定才跑；全部只送 GET，非 GET 一律擋掉）----
  const meta2 = { date: meta.date, browser: meta.browser, shots: {} };
  const guarded = async (w, h, scale) => {
    const ctx = await browser.newContext({ viewport: { width: w, height: h }, deviceScaleFactor: scale });
    const pg = await ctx.newPage();
    pg._blocked = [];
    await pg.route('**/*', (r) => {
      const q = r.request();
      if (q.method() !== 'GET' && q.method() !== 'HEAD') { pg._blocked.push(q.method() + ' ' + new URL(q.url()).pathname); return r.abort(); }
      return r.continue();
    });
    return pg;
  };
  if (wantOnly('admin')) {
    if (!LOCAL) throw new Error('admin 需要 --local 本機 controller 網址');
    const pg = await guarded(1440, 900, SCALE);
    await pg.goto(LOCAL + '/admin', { waitUntil: 'domcontentloaded' }); await sleep(5000);
    const txt = await pg.evaluate(() => document.body.innerText);
    // 畫面上若出現信箱或位址就停下來，不存圖
    if (/[\w.+-]+@[\w-]+\.[\w.]+|\b\d{1,3}(\.\d{1,3}){3}\b/.test(txt)) throw new Error('後台畫面含信箱或位址，需要遮蔽後再截');
    const f = path.join(OUT, 'shot_admin.png');
    await pg.screenshot({ path: f });
    meta2.shots.admin = { viewport: '1440x900', blocked: pg._blocked };
    console.log('截好 admin');
    await pg.context().close();
  }
  if (wantOnly('jaeger_trace')) {
    if (!JAEGER) throw new Error('jaeger_trace 需要 --jaeger 本機 Jaeger 網址');
    const j = (u) => fetch(JAEGER + u).then((r) => r.text());
    const svcs = JSON.parse(await j('/api/v3/services')).services;
    const t1 = new Date().toISOString().replace(/\.\d+Z$/, 'Z');
    const t0 = new Date(Date.now() - 3600e3).toISOString().replace(/\.\d+Z$/, 'Z');
    // 找跨裝置的 trace：同一條 trace 裡同時有 sensor.report 與 coap.on_queue。找不到就如實記下實際看到的。
    const byTrace = {};
    for (const sv of svcs) {
      const body = await j(`/api/v3/traces?query.service_name=${encodeURIComponent(sv)}&query.start_time_min=${t0}&query.start_time_max=${t1}&query.search_depth=60`);
      for (const line of body.split('\n').filter(Boolean)) {
        const o = JSON.parse(line); const r = o.result || o;
        for (const rs of r.resourceSpans || []) for (const ss of rs.scopeSpans) for (const sp of ss.spans) {
          (byTrace[sp.traceId] = byTrace[sp.traceId] || []).push(sp.name);
        }
      }
    }
    const cross = Object.entries(byTrace).filter(([, n]) => n.includes('sensor.report') && n.includes('coap.on_queue'));
    const two = Object.entries(byTrace).filter(([, n]) => n.includes('coap.on_queue') && n.includes('engine.report'));
    const pick = (cross[0] || two[0] || [])[0];
    meta2.shots.jaeger_trace = { services: svcs, traces_seen: Object.keys(byTrace).length, cross_device_found: cross.length > 0, picked_spans: pick ? byTrace[pick] : null };
    if (pick) {
      const pg = await guarded(1440, 700, SCALE);
      await pg.goto(`${JAEGER}/trace/${pick}`, { waitUntil: 'domcontentloaded' }); await sleep(4000);
      // 只截頂端的時間軸，不展開 span 的標籤（標籤可能有位址）
      await pg.screenshot({ path: path.join(OUT, 'shot_jaeger_trace.png'), clip: { x: 0, y: 0, width: 1440, height: 330 } });
      console.log('截好 jaeger_trace（跨裝置：' + (cross.length > 0) + '）');
      await pg.context().close();
    }
  }
  if (wantOnly('devtools_h3')) {
    const pg = await guarded(1440, 900, 1);
    await pg.route('**/cdn-cgi/**', (r) => r.abort()); // Cloudflare 的分析信標，擋掉
    const cdp = await pg.context().newCDPSession(pg);
    await cdp.send('Network.enable');
    const seen = {}; // url path -> 協定計次（CDP 的 response.protocol）
    cdp.on('Network.responseReceived', (e) => {
      const u = new URL(e.response.url);
      if (u.host !== new URL(BASE).host) return;
      const k = (e.type === 'EventSource' || u.pathname === '/api/stream' ? 'SSE ' : '') + u.pathname.replace(/-[0-9a-f]{8,}/g, '-*');
      seen[k] = seen[k] || {}; seen[k][e.response.protocol] = (seen[k][e.response.protocol] || 0) + 1;
    });
    const rounds = [];
    for (let i = 0; i < 5; i++) {
      if (i === 0) await pg.goto(BASE + '/', { waitUntil: 'load' }); else await pg.reload({ waitUntil: 'load' });
      await sleep(6000);
      rounds.push(await pg.evaluate(() => {
        const n = performance.getEntriesByType('navigation')[0];
        return { nav: n.nextHopProtocol, res: performance.getEntriesByType('resource').filter((e) => e.nextHopProtocol).map((e) => ({ path: new URL(e.name).pathname.replace(/-[0-9a-f]{8,}/g, '-*'), type: e.initiatorType, proto: e.nextHopProtocol })) };
      }));
    }
    fs.writeFileSync(path.join(OUT, 'h3-meta.json'), JSON.stringify({ date: meta.date, browser: meta.browser, base_host: new URL(BASE).host, reloads: rounds.length, rounds, cdp_by_path: seen, blocked: pg._blocked }, null, 1));
    console.log('h3 實測已寫入 h3-meta.json，下一步 python3 tools/report/build_figures.py 畫表格圖');
    meta2.shots.devtools_h3 = { blocked: pg._blocked };
    await pg.context().close();
  }
  if (Object.keys(meta2.shots).length) fs.writeFileSync(path.join(OUT, 'shots-meta-local.json'), JSON.stringify(meta2, null, 1));

  if (!ONLY_LOCAL) fs.writeFileSync(path.join(OUT, 'shots-meta.json'), JSON.stringify(meta, null, 1));
  await browser.close();
  console.log('完成', OUT);
})().catch((e) => { console.error(e); process.exit(1); });
