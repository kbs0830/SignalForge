// 從公開網址截報告與簡報用的畫面，輸出 shot_<鍵>.png 與 shots-meta.json。只送 GET，不按任何控制按鈕。
// 用法（在有 playwright-core 的資料夾執行，或設 NODE_PATH 指到它的 node_modules）：
//   node tools/report/capture_shots.js --out <輸出資料夾> [--base https://網址] [--only 鍵,鍵] [--scale 2]
// 輸出資料夾沒給就寫到 docs/presentation/private/figures（已 gitignore）。需要本機的 Chrome（channel: 'chrome'）。
// 能自動截的鍵：dash_desktop、dash_mobile、map_west_left、map_west_through、dash_exp、dash_perf、lab_overview、lab_compare
// 其他鍵（dash_before_after 要切換配置、devtools_h3、jaeger_trace、admin、demo_video）要人工，見 figures-todo.md。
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
      const h = p.getByRole('heading', { name: '結論' }).first();
      await h.scrollIntoViewIfNeeded();
      await sleep(1200);
      await save('lab_compare', p, { note: '路口實驗室的「結論」區塊（標誌標線、燈號控制）' });
    }
    meta.nonGet = (meta.nonGet || []).concat(p._bad);
    await p.context().close();
  }

  fs.writeFileSync(path.join(OUT, 'shots-meta.json'), JSON.stringify(meta, null, 1));
  await browser.close();
  console.log('完成', OUT);
})().catch((e) => { console.error(e); process.exit(1); });
