// 瀏覽器實測範本：開頁面、讀數據、截圖（桌機 1440 寬與手機 375×812）、回報主控台錯誤與橫向捲動。
//
//   NODE_PATH=<含 playwright-core 的 node_modules> node tools/dev/verify_example.js <網址> <輸出資料夾> [--wait 秒]
//
//   例：node tools/dev/verify_example.js http://127.0.0.1:18787 <暫存資料夾>/shots --wait 40
//
// 只讀規則（寫死在 guard 裡）：
//   網址主機不是 127.0.0.1 或 localhost（正式站、對外網址）時，完全不點擊、不送非 GET 請求，
//   只開頁面、讀文字、截圖。要加按鈕操作，先用 interactive() 判斷。
// 需要：playwright-core 與本機 Chrome（channel: 'chrome'）。沒有套件不要自己裝，先問使用者。
const { chromium } = require('playwright-core');
const fs = require('fs');

const BASE = (process.argv[2] || '').replace(/\/$/, '');
const OUT = process.argv[3];
const waitIdx = process.argv.indexOf('--wait');
const WAIT_S = waitIdx > 0 ? Number(process.argv[waitIdx + 1]) : 20;
if (!/^https?:\/\//.test(BASE) || !OUT) {
  console.error('用法：node verify_example.js <網址> <輸出資料夾> [--wait 秒]');
  process.exit(2);
}
fs.mkdirSync(OUT, { recursive: true });

// 只有本機測試站可以做會改變狀態的事（點按鈕、POST）
const HOST = new URL(BASE).hostname;
const interactive = () => HOST === '127.0.0.1' || HOST === 'localhost';

const T0 = Date.now();
const log = (...a) => console.log(((Date.now() - T0) / 1000).toFixed(1).padStart(6), ...a);

(async () => {
  log('模式：', interactive() ? '本機測試站（可操作）' : '只讀（不點擊、不送非 GET）');
  const browser = await chromium.launch({ channel: 'chrome', headless: true });
  const errors = [];
  const watch = (page, tag) => {
    page.on('console', (m) => { if (m.type() === 'error') errors.push(`${tag} ${m.text().slice(0, 140)}`); });
    page.on('pageerror', (e) => errors.push(`${tag} pageerror ${String(e).slice(0, 140)}`));
  };

  // ---- 桌機 1440 寬 ----
  const ctx = await browser.newContext({ viewport: { width: 1440, height: 900 } });
  const page = await ctx.newPage();
  watch(page, '桌機');
  await page.goto(BASE + '/', { waitUntil: 'domcontentloaded' });
  await page.waitForTimeout(WAIT_S * 1000); // 重置後車流要累積 40–60 秒才有車

  // 讀數據帶上「標題＼n數字 單位」這種排法的數字；找不到回 '-'。
  // k 是標題文字、u 是單位，依實際頁面改。
  const snap = () => page.evaluate(() => {
    const t = document.body.innerText;
    const num = (k, u) => {
      const m = t.match(new RegExp(k + '[^\\n]*\\n\\s*([\\d.—/]+)\\s*' + u));
      return m ? m[1] : '-';
    };
    return {
      west: num('西側排隊', '輛'),
      east: num('東側排隊', '輛'),
      wait: num('平均等待', '秒'),
      // 目前被選中的按鈕（aria-pressed="true"）
      selected: [...document.querySelectorAll('button[aria-pressed="true"]')].map((b) => b.innerText.trim()),
      cooldown: (t.match(/[^\n]{0,8}冷卻[^\n]{0,8}秒/g) || []).join(';'),
    };
  });
  const show = async (tag) => {
    const s = await snap();
    log(tag, `西 ${s.west} 東 ${s.east} 等待 ${s.wait}｜選中 ${s.selected.join(',')}｜${s.cooldown}`);
    return s;
  };

  await show('首頁');
  await page.screenshot({ path: OUT + '/desktop-top.png' });
  await page.screenshot({ path: OUT + '/desktop-full.png', fullPage: true });

  // ---- 加自己的步驟（範例，預設不執行）----
  // if (interactive()) {
  //   const btn = (re) => page.getByRole('button', { name: re }).first();
  //   await btn(/^4×$/).click();
  //   for (let i = 0; i < 6; i++) { await page.waitForTimeout(2000); await show('4×'); }
  //   await page.screenshot({ path: OUT + '/desktop-4x.png' });
  //   // 後台 API（本機）：非 GET 要帶標頭 x-signalforge-admin: 1，同一種操作 2 秒內重複會 429
  //   // const r = await fetch(BASE + '/api/admin/lock', { method: 'POST',
  //   //   headers: { 'content-type': 'application/json', 'x-signalforge-admin': '1' },
  //   //   body: JSON.stringify({ locked: false }) });
  //   // log('lock', r.status);
  // }
  // 公開控制按鈕有 20 秒現實秒的冷卻，要等冷卻再按，不是 bug。
  // 切換路由用 page.goto(BASE + '/#/lab')；讀頁面文字用 page.evaluate(() => document.body.innerText)。

  const dScroll = await page.evaluate(() => document.documentElement.scrollWidth > window.innerWidth + 1);
  log('桌機橫向捲動？', dScroll);

  // ---- 手機 375×812 ----
  const m = await browser.newContext({
    viewport: { width: 375, height: 812 }, deviceScaleFactor: 2, isMobile: true, hasTouch: true,
  });
  const mp = await m.newPage();
  watch(mp, '手機');
  await mp.goto(BASE + '/', { waitUntil: 'domcontentloaded' });
  await mp.waitForTimeout(8000);
  await mp.screenshot({ path: OUT + '/mobile-top.png' });
  await mp.screenshot({ path: OUT + '/mobile-full.png', fullPage: true });
  const mScroll = await mp.evaluate(() => document.documentElement.scrollWidth > window.innerWidth + 1);
  log('手機橫向捲動？', mScroll);

  log('主控台錯誤數', errors.length, errors.slice(0, 4));
  await browser.close();
})().catch((e) => { console.log('FAILED', e.message); process.exit(1); });
