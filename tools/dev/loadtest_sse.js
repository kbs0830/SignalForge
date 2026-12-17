#!/usr/bin/env node
// SSE 壓力測試：量「同時有多少人開著首頁」時控制器撐不撐得住。
//
// 每個觀看者在伺服器上只占一條 /api/stream 的 SSE 長連線，這支工具就是在 R 秒內
// 平均開出 N 條這種連線，維持 H 秒後全部關掉，並量測：
//   - 成功連上、連線失敗、中途斷線的數量（含原因分類）
//   - 每條連線收到的 state 事件數（對照應收到的數）與事件到達間隔（p50／p95／p99／最大）
//   - 端到端延遲（事件內的 server_ms 與收到當下的時間差；同一台機器，時鐘相同）
//   - 每條連線每秒的線上位元組（用 socket.bytesRead，壓縮與否分開記）
//   - 壓測程式自己的事件迴圈延遲（用來判斷瓶頸是不是在壓測端）
//
// 用法：
//   node tools/dev/loadtest_sse.js <base-url> --clients N --ramp-s R --hold-s H [選項]
//
// 選項：
//   --json <檔案>        把完整結果寫成 JSON
//   --gzip               帶 Accept-Encoding: gzip（量壓縮後的位元組數；SSE 預設不壓縮）
//   --procs K            分成 K 個子行程（單一行程事件迴圈延遲升高時使用）
//   --hz F               預期 state 事件頻率（次／秒），預設 1，用來算「應收到的數」
//   --src-ips K          用 K 個本機迴圈位址當來源，避免臨時埠不夠（預設 1）
//   --stall M            另外開 M 條「只連不讀」的連線（不計入統計）
//   --reconnect-n M      維持期間的 --reconnect-at 秒，把 M 條連線同時砍掉再立刻重連
//   --reconnect-at S     見上
//
// 安全：只允許對本機（127.0.0.1 或 localhost）施壓；--clients 上限 12000。
// 不安裝任何套件，只用 Node 內建模組。

'use strict';

const http = require('node:http');
const net = require('node:net');
const fs = require('node:fs');
const { fork } = require('node:child_process');
const { monitorEventLoopDelay, performance } = require('node:perf_hooks');

const MAX_CLIENTS = 12000;
const HIST_MAX_MS = 20000;

// ---------- 參數 ----------

function parseArgs(argv) {
  const a = {
    clients: 0, rampS: 10, holdS: 30, gzip: false, procs: 1, hz: 1, srcIps: 1,
    stall: 0, reconnectN: 0, reconnectAt: 0, json: null, url: null, worker: false,
  };
  const need = (i) => {
    if (i + 1 >= argv.length) die(`參數 ${argv[i]} 缺值`);
    return argv[i + 1];
  };
  for (let i = 0; i < argv.length; i++) {
    const k = argv[i];
    switch (k) {
      case '--clients': a.clients = Number(need(i++)); break;
      case '--ramp-s': a.rampS = Number(need(i++)); break;
      case '--hold-s': a.holdS = Number(need(i++)); break;
      case '--procs': a.procs = Number(need(i++)); break;
      case '--hz': a.hz = Number(need(i++)); break;
      case '--src-ips': a.srcIps = Number(need(i++)); break;
      case '--stall': a.stall = Number(need(i++)); break;
      case '--reconnect-n': a.reconnectN = Number(need(i++)); break;
      case '--reconnect-at': a.reconnectAt = Number(need(i++)); break;
      case '--json': a.json = need(i++); break;
      case '--gzip': a.gzip = true; break;
      case '--worker': a.worker = true; break;
      default:
        if (k.startsWith('--')) die(`不認得的參數 ${k}`);
        a.url = k;
    }
  }
  return a;
}

function die(msg) {
  console.error(`錯誤：${msg}`);
  process.exit(2);
}

function checkTarget(a) {
  if (!a.url) die('缺少 <base-url>');
  let u;
  try { u = new URL(a.url); } catch { die('base-url 不是合法網址'); }
  if (u.protocol !== 'http:') die('只支援 http://（本機測試）');
  if (u.hostname !== '127.0.0.1' && u.hostname !== 'localhost') {
    die('只允許對 127.0.0.1 或 localhost 施壓');
  }
  if (!(a.clients >= 1) || a.clients > MAX_CLIENTS) die(`--clients 必須在 1 到 ${MAX_CLIENTS}`);
  if (!(a.holdS > 0) || !(a.rampS >= 0)) die('--ramp-s／--hold-s 不合理');
  if (!(a.procs >= 1) || a.procs > 32) die('--procs 必須在 1 到 32');
  if (!(a.srcIps >= 1) || a.srcIps > 64) die('--src-ips 必須在 1 到 64');
  if (a.reconnectN > a.clients) die('--reconnect-n 不能大於 --clients');
  return { host: u.hostname === 'localhost' ? '127.0.0.1' : u.hostname, port: Number(u.port || 80) };
}

// ---------- 直方圖（1 ms 一格，超過上限併入最後一格） ----------

class Hist {
  constructor() { this.b = new Uint32Array(HIST_MAX_MS + 1); this.n = 0; this.max = 0; this.sum = 0; }
  add(ms) {
    const v = ms < 0 ? 0 : ms;
    const i = Math.min(HIST_MAX_MS, Math.round(v));
    this.b[i]++; this.n++; this.sum += v; if (v > this.max) this.max = v;
  }
  merge(o) {
    for (let i = 0; i < this.b.length; i++) this.b[i] += o.b[i];
    this.n += o.n; this.sum += o.sum; if (o.max > this.max) this.max = o.max;
  }
  pct(p) {
    if (this.n === 0) return null;
    const target = Math.ceil((p / 100) * this.n);
    let acc = 0;
    for (let i = 0; i < this.b.length; i++) { acc += this.b[i]; if (acc >= target) return i; }
    return HIST_MAX_MS;
  }
  summary() {
    return {
      n: this.n, mean: this.n ? round(this.sum / this.n) : null,
      p50: this.pct(50), p95: this.pct(95), p99: this.pct(99), max: this.n ? round(this.max) : null,
    };
  }
  toJSON() { return { n: this.n, max: this.max, sum: this.sum, b: Array.from(this.b) }; }
  static from(o) { const h = new Hist(); h.n = o.n; h.max = o.max; h.sum = o.sum; h.b = Uint32Array.from(o.b); return h; }
}

const round = (x) => Math.round(x * 100) / 100;

function bump(map, key) { map[key] = (map[key] || 0) + 1; }

// ---------- 子行程：負責一部分連線 ----------

async function runWorker(cfg) {
  const { host, port, share, rampMs, holdMs, gzip, stall, startAt, reconnectN, reconnectAtMs, srcIps, idBase } = cfg;
  const agent = new http.Agent({ keepAlive: false, maxSockets: Infinity });
  const lag = monitorEventLoopDelay({ resolution: 10 });
  lag.enable();

  const stats = {
    attempted: 0, opened: 0, failed: {}, dropped: {}, connectMs: new Hist(), firstEventMs: new Hist(),
    interval: new Hist(), latency: new Hist(), stateEvents: 0, healthEvents: 0, otherEvents: 0,
    expectedEvents: 0, perConn: [], reconMs: new Hist(), reconFailed: 0, reconTotal: 0,
    wireBytesPlain: 0, wireBytesGzip: 0, encodedSeen: 0, activeConnSeconds: 0, secsPlain: 0, secsGzip: 0, measured: 0, below97: 0,
  };
  const conns = [];
  let stopping = false;

  function open(c, isRecon) {
    const t0 = performance.now();
    c.t0 = t0; c.recon = isRecon; c.opened = false; c.gotFirst = false; c.lastState = 0; c.closed = false;
    if (!isRecon) stats.attempted++; else stats.reconTotal++;
    const headers = { Accept: 'text/event-stream', 'Cache-Control': 'no-cache' };
    if (gzip) headers['Accept-Encoding'] = 'gzip';
    const opts = { host, port, path: '/api/stream', method: 'GET', headers, agent };
    if (srcIps > 1) opts.localAddress = `127.0.0.${1 + (c.id % srcIps)}`;
    const req = http.request(opts);
    c.req = req;
    req.on('response', (res) => {
      if (c.closed) { res.destroy(); return; }
      if (res.statusCode !== 200) {
        fail(c, `http_${res.statusCode}`); res.destroy(); return;
      }
      c.opened = true; c.res = res; c.sock = res.socket; c.openedAt = performance.now();
      c.encoded = !!res.headers['content-encoding'];
      if (!c.recon) stats.opened++;
      if (!c.recon) stats.connectMs.add(c.openedAt - t0);
      res.on('data', (chunk) => onData(c, chunk));
      res.on('error', (e) => drop(c, e.code || 'res_error'));
      res.on('aborted', () => drop(c, 'aborted'));
      res.on('end', () => drop(c, 'server_end'));
      res.on('close', () => drop(c, 'closed'));
    });
    req.on('error', (e) => { if (!c.opened) fail(c, e.code || e.message); else drop(c, e.code || 'error'); });
    req.end();
  }

  function fail(c, reason) {
    if (c.closed) return;
    c.closed = true;
    if (c.recon) { stats.reconFailed++; return; }
    bump(stats.failed, reason);
  }

  function drop(c, reason) {
    if (c.closed) return;
    c.closed = true;
    if (c.intentional || stopping) return;
    if (c.recon) { stats.reconFailed++; return; }
    bump(stats.dropped, reason);
  }

  function onData(c, chunk) {
    const now = performance.now();
    if (c.encoded) return;
    const s = chunk.toString('latin1');
    if (!c.gotFirst && s.includes('event:')) {
      c.gotFirst = true;
      if (c.recon) stats.reconMs.add(now - c.t0); else stats.firstEventMs.add(now - c.t0);
    }
    if (s.includes('event: state')) {
      c.states++;
      stats.stateEvents++;
      if (c.lastState && c.states > 1) stats.interval.add(now - c.lastState);
      c.lastState = now;
      // 新連線的第一筆是 watch 當下的舊值（最多 1 秒前），不算進間隔與延遲
      const m = c.states > 1 ? /"server_ms":(\d+)/.exec(s) : null;
      if (m) stats.latency.add(Date.now() - Number(m[1]));
    } else if (s.includes('event: health')) {
      stats.healthEvents++;
    } else if (s.includes('event: event')) {
      stats.otherEvents++;
    }
  }

  // 排程：在 rampMs 內平均開出
  const t00 = startAt;
  const waitStart = t00 - Date.now();
  if (waitStart > 0) await sleep(waitStart);
  const t0 = performance.now();
  for (let i = 0; i < share; i++) {
    const c = { id: idBase + i, states: 0, intentional: false, openedAt: 0 };
    conns.push(c);
    const due = share > 1 ? (i / share) * rampMs : 0;
    const wait = t0 + due - performance.now();
    if (wait > 1) await sleep(wait);
    open(c, false);
  }

  // 只連不讀的連線：連上後立即暫停讀取，讓核心緩衝區填滿
  const stallSocks = [];
  for (let i = 0; i < stall; i++) {
    const s = net.connect({ host, port });
    s.on('connect', () => {
      s.write(`GET /api/stream HTTP/1.1\r\nHost: ${host}:${port}\r\nAccept: text/event-stream\r\n\r\n`);
      s.pause();
    });
    s.on('error', () => {});
    stallSocks.push(s);
  }

  // 維持期（從爬升結束起算）
  const holdStart = performance.now();
  let reconTimer = null;
  if (reconnectN > 0) {
    reconTimer = setTimeout(() => {
      const open_ = conns.filter((c) => c.opened && !c.closed).slice(0, reconnectN);
      for (const c of open_) {
        c.intentional = true;
        if (c.sock) c.sock.resetAndDestroy ? c.sock.resetAndDestroy() : c.sock.destroy();
      }
      for (const c of open_) {
        const nc = { id: c.id, states: 0, intentional: false, openedAt: 0 };
        conns.push(nc);
        open(nc, true);
      }
    }, reconnectAtMs);
  }
  // 每 5 秒印一次進度
  const prog = setInterval(() => {
    process.send && process.send({ type: 'progress', opened: stats.opened, failed: sum(stats.failed), dropped: sum(stats.dropped), states: stats.stateEvents });
  }, 5000);

  const left = holdMs - (performance.now() - holdStart);
  if (left > 0) await sleep(left);
  clearInterval(prog);
  if (reconTimer) clearTimeout(reconTimer);

  // 收尾：先結算每條連線的位元組與事件數，再用 RST 關掉（避免臨時埠卡在 TIME_WAIT）
  stopping = true;
  const endAt = performance.now();
  for (const c of conns) {
    if (!c.opened || !c.sock || c.recon) continue;
    const secs = (endAt - c.openedAt) / 1000;
    const bytes = c.sock.bytesRead;
    stats.activeConnSeconds += secs;
    if (c.encoded) { stats.wireBytesGzip += bytes; stats.secsGzip += secs; stats.encodedSeen++; } else { stats.wireBytesPlain += bytes; stats.secsPlain += secs; }
    if (!c.closed || c.states > 0) {
      stats.expectedEvents += secs * cfg.hz;
      stats.perConn.push(c.states);
      stats.measured++;
      if (c.states < 0.97 * secs * cfg.hz) stats.below97++;
    }
  }
  for (const c of conns) {
    c.intentional = true;
    try { if (c.sock) { c.sock.resetAndDestroy ? c.sock.resetAndDestroy() : c.sock.destroy(); } else if (c.req) c.req.destroy(); } catch {}
  }
  for (const s of stallSocks) { try { s.resetAndDestroy ? s.resetAndDestroy() : s.destroy(); } catch {} }
  lag.disable();

  // 每條連線收到的 state 數，只回傳摘要避免訊息太大
  const pc = stats.perConn.slice().sort((x, y) => x - y);
  const out = {
    attempted: stats.attempted, opened: stats.opened, failed: stats.failed, dropped: stats.dropped,
    connectMs: stats.connectMs, firstEventMs: stats.firstEventMs, interval: stats.interval, latency: stats.latency,
    stateEvents: stats.stateEvents, healthEvents: stats.healthEvents, otherEvents: stats.otherEvents,
    expectedEvents: stats.expectedEvents, perConnSorted: pc.length > 20000 ? pc.filter((_, i) => i % 2 === 0) : pc,
    reconMs: stats.reconMs, reconFailed: stats.reconFailed, reconTotal: stats.reconTotal,
    wireBytesPlain: stats.wireBytesPlain, wireBytesGzip: stats.wireBytesGzip, encodedSeen: stats.encodedSeen,
    activeConnSeconds: stats.activeConnSeconds, secsPlain: stats.secsPlain, secsGzip: stats.secsGzip, measured: stats.measured, below97: stats.below97,
    loopLagMs: { mean: round(lag.mean / 1e6), p99: round(lag.percentile(99) / 1e6), max: round(lag.max / 1e6) },
    clientRssMb: round(process.memoryUsage().rss / 1048576),
  };
  return out;
}

const sum = (m) => Object.values(m).reduce((a, b) => a + b, 0);
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

// ---------- 主行程：分工與彙整 ----------

function mergeMaps(list) {
  const out = {};
  for (const m of list) for (const [k, v] of Object.entries(m)) out[k] = (out[k] || 0) + v;
  return out;
}

function pctOfSorted(arr, p) {
  if (!arr.length) return null;
  return arr[Math.min(arr.length - 1, Math.floor((p / 100) * arr.length))];
}

async function runMain(a) {
  const { host, port } = checkTarget(a);
  const startAt = Date.now() + 1500 + 200 * a.procs;
  const shares = [];
  const base = Math.floor(a.clients / a.procs);
  let rem = a.clients % a.procs;
  let idBase = 0;
  for (let k = 0; k < a.procs; k++) {
    const n = base + (rem-- > 0 ? 1 : 0);
    shares.push({ n, idBase });
    idBase += n;
  }
  const reconShare = (k) => Math.floor(a.reconnectN / a.procs) + (k < a.reconnectN % a.procs ? 1 : 0);
  const stallShare = (k) => Math.floor(a.stall / a.procs) + (k < a.stall % a.procs ? 1 : 0);

  console.log(`[loadtest] clients=${a.clients} ramp=${a.rampS}s hold=${a.holdS}s procs=${a.procs} gzip=${a.gzip} stall=${a.stall} reconnect=${a.reconnectN}@${a.reconnectAt}s`);
  const results = [];
  const progress = new Array(a.procs).fill(null);
  await Promise.all(shares.map((sh, k) => new Promise((resolve, reject) => {
    const child = fork(__filename, ['--worker'], { stdio: ['ignore', 'inherit', 'inherit', 'ipc'], execArgv: ['--max-old-space-size=4096'] });
    child.on('message', (m) => {
      if (m.type === 'ready') {
        child.send({
          type: 'start',
          cfg: {
            host, port, share: sh.n, idBase: sh.idBase, rampMs: a.rampS * 1000, holdMs: a.holdS * 1000,
            gzip: a.gzip, stall: stallShare(k), startAt, reconnectN: reconShare(k),
            reconnectAtMs: a.rampS * 1000 + a.reconnectAt * 1000, srcIps: a.srcIps, hz: a.hz,
          },
        });
      } else if (m.type === 'progress') {
        progress[k] = m;
      } else if (m.type === 'result') {
        results[k] = m.data; resolve(); child.kill();
      }
    });
    child.on('error', reject);
    child.on('exit', (code) => { if (!results[k]) reject(new Error(`子行程 ${k} 結束碼 ${code}`)); });
  })).concat([(async () => {
    // 進度列印（每 5 秒）
    const end = startAt + (a.rampS + a.holdS) * 1000;
    while (Date.now() < end + 500) {
      await sleep(5000);
      const ps = progress.filter(Boolean);
      if (ps.length) console.log(`[loadtest] t+${Math.round((Date.now() - startAt) / 1000)}s opened=${ps.reduce((s, p) => s + p.opened, 0)} failed=${ps.reduce((s, p) => s + p.failed, 0)} dropped=${ps.reduce((s, p) => s + p.dropped, 0)}`);
    }
  })()]));

  // 合併
  const R = results.filter(Boolean).map((r) => ({
    ...r,
    connectMs: Hist.from(r.connectMs), firstEventMs: Hist.from(r.firstEventMs), interval: Hist.from(r.interval),
    latency: Hist.from(r.latency), reconMs: Hist.from(r.reconMs),
  }));
  const hm = (key) => { const h = new Hist(); for (const r of R) h.merge(r[key]); return h; };
  const opened = R.reduce((s, r) => s + r.opened, 0);
  const attempted = R.reduce((s, r) => s + r.attempted, 0);
  const failed = mergeMaps(R.map((r) => r.failed));
  const dropped = mergeMaps(R.map((r) => r.dropped));
  const expected = R.reduce((s, r) => s + r.expectedEvents, 0);
  const got = R.reduce((s, r) => s + r.stateEvents, 0);
  const perConn = R.flatMap((r) => r.perConnSorted).sort((x, y) => x - y);
  const secs = R.reduce((s, r) => s + r.activeConnSeconds, 0);
  const plain = R.reduce((s, r) => s + r.wireBytesPlain, 0);
  const gz = R.reduce((s, r) => s + r.wireBytesGzip, 0);
  const secsPlain = R.reduce((s, r) => s + r.secsPlain, 0);
  const secsGzip = R.reduce((s, r) => s + r.secsGzip, 0);
  const encodedSeen = R.reduce((s, r) => s + r.encodedSeen, 0);
  const lagMax = Math.max(...R.map((r) => r.loopLagMs.max));
  const lagP99 = Math.max(...R.map((r) => r.loopLagMs.p99));
  const lagMean = round(R.reduce((s, r) => s + r.loopLagMs.mean, 0) / R.length);
  const failTotal = sum(failed);
  const dropTotal = sum(dropped);

  const result = {
    config: { clients: a.clients, rampS: a.rampS, holdS: a.holdS, procs: a.procs, gzip: a.gzip, hz: a.hz, srcIps: a.srcIps, stall: a.stall, reconnectN: a.reconnectN, reconnectAt: a.reconnectAt },
    connections: {
      attempted, opened, failed, dropped,
      failRate: round(((failTotal + dropTotal) / Math.max(1, attempted)) * 100),
      connectMs: hm('connectMs').summary(), firstEventMs: hm('firstEventMs').summary(),
    },
    events: {
      stateReceived: got, stateExpected: Math.round(expected),
      receivedPct: expected > 0 ? round((got / expected) * 100) : null,
      connsBelow97Pct: perConn.length ? null : 0,
      perConnStatePerSec: secs > 0 ? round(got / secs) : null,
      perConnTotals: { p1: pctOfSorted(perConn, 1), p50: pctOfSorted(perConn, 50), max: perConn.length ? perConn[perConn.length - 1] : null, min: perConn.length ? perConn[0] : null },
      healthReceived: R.reduce((s, r) => s + r.healthEvents, 0), otherReceived: R.reduce((s, r) => s + r.otherEvents, 0),
      intervalMs: hm('interval').summary(), latencyMs: hm('latency').summary(),
    },
    bandwidth: {
      note: 'wire bytes = socket.bytesRead（含 HTTP 標頭與 chunked 框架）；以連線存活秒數平均',
      plainBytesPerConnPerSec: secsPlain > 0 ? round(plain / secsPlain) : null,
      gzipBytesPerConnPerSec: secsGzip > 0 ? round(gz / secsGzip) : null,
      sseContentEncodingSeen: encodedSeen,
      totalWireBytes: plain + gz,
    },
    client: { loopLagMs: { mean: lagMean, p99: lagP99, max: lagMax }, rssMbPerProc: R.map((r) => r.clientRssMb) },
    reconnect: a.reconnectN > 0 ? {
      requested: a.reconnectN, total: R.reduce((s, r) => s + r.reconTotal, 0), failed: R.reduce((s, r) => s + r.reconFailed, 0),
      firstEventMs: hm('reconMs').summary(),
    } : null,
    stall: a.stall,
  };
  // 每條連線各自對照自己的存活秒數：收到數 < 97% 應收數的連線比例
  const measured = R.reduce((s, r) => s + r.measured, 0);
  const below = R.reduce((s, r) => s + r.below97, 0);
  result.events.connsBelow97Pct = measured ? round((below / measured) * 100) : null;

  console.log(JSON.stringify(result, null, 2));
  if (a.json) fs.writeFileSync(a.json, JSON.stringify(result, null, 2));
}

// ---------- 進入點 ----------

const args = parseArgs(process.argv.slice(2));
if (args.worker) {
  process.on('message', async (m) => {
    if (m.type !== 'start') return;
    const data = await runWorker(m.cfg);
    process.send({ type: 'result', data: JSON.parse(JSON.stringify(data)) }, () => process.exit(0));
  });
  process.send({ type: 'ready' });
} else {
  runMain(args).then(() => process.exit(0), (e) => { console.error(e); process.exit(1); });
}
