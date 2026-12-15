// @ts-check
// 建立／更新 Cloudflare Access 應用程式「SignalForge 後台」（2026-12-15，使用者：「我後段要同一套 nkust 驗證」＝kbs0830 雷達資料頁那一套）。
// 可重跑：已經有就更新成下面的設定，沒有就建立；不碰 kbs0830 既有的 Access 應用程式與原則。
//
//   node scripts/cf-access-admin.js --dry   只印會做什麼，不改 Cloudflare、不寫檔
//   node scripts/cf-access-admin.js         建立／更新，並把 CF_ACCESS_TEAM、CF_ACCESS_AUD、ADMIN_EMAIL 寫進 secrets/controller.env
//
// 範圍：traffic.kbs0830.com 的 /admin、/api/admin（各含底下的路徑）。
// 登入：沿用帳號裡既有的 Google 身分提供者；原則：email 網域 nkust.edu.tw ＋ 站長本人（ADMIN_EMAIL）。
// 金鑰：沿用 kbs0830 專案 .env.local 的 CLOUDFLARE_CONFIG_TOKEN（Access 應用程式與原則：編輯）。只讀進記憶體，不印、不寫進本 repo。
//   kbs0830 的 .env.local 位置預設是 %USERPROFILE%/Desktop/kbs0830_web-master/.env.local，可用環境變數 KBS_ENV_FILE 改。
// controller 端另有程式再驗一次 JWT（簽章、iss、aud、到期、email 網域），Access 規則被誤改也不會漏放。

"use strict";
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");

const API = "https://api.cloudflare.com/client/v4";
const ZONE = "kbs0830.com";
const HOST = "traffic.kbs0830.com";
const APP_NAME = "SignalForge 後台";
const POLICY_NAME = "nkust 網域與站長";
const DOMAIN = "nkust.edu.tw";
const PATHS = ["/admin", "/api/admin"];
const dry = process.argv.includes("--dry");

const KBS_ENV = process.env.KBS_ENV_FILE || path.join(os.homedir(), "Desktop", "kbs0830_web-master", ".env.local");
const OUT_ENV = path.resolve(__dirname, "..", "secrets", "controller.env");

/** @param {string} file @returns {Record<string, string>} */
function readEnv(file) {
  /** @type {Record<string, string>} */
  const out = {};
  for (const line of fs.readFileSync(file, "utf8").split(/\r?\n/)) {
    const m = /^([A-Za-z_][A-Za-z0-9_]*)=(.*)$/.exec(line.trim());
    if (m) out[m[1]] = m[2].trim().replace(/^["']|["']$/g, "");
  }
  return out;
}

/** 設定或取代一個鍵（保留其他行與換行格式），不印值。 @param {string} file @param {string} key @param {string} value */
function writeEnvVar(file, key, value) {
  const text = fs.existsSync(file) ? fs.readFileSync(file, "utf8") : "";
  const eol = text.includes("\r\n") ? "\r\n" : "\n";
  const lines = text === "" ? [] : text.split(/\r?\n/);
  if (lines.length && lines[lines.length - 1] === "") lines.pop();
  const i = lines.findIndex((l) => l.startsWith(`${key}=`));
  if (i >= 0) lines[i] = `${key}=${value}`;
  else lines.push(`${key}=${value}`);
  fs.writeFileSync(file, lines.join(eol) + eol, "utf8");
}

const kbs = readEnv(KBS_ENV);

/** @param {string} p @param {RequestInit} [init] @returns {Promise<any>} */
async function cf(p, init) {
  const token = kbs.CLOUDFLARE_CONFIG_TOKEN;
  if (!token) throw new Error("kbs0830 的 .env.local 裡沒有 CLOUDFLARE_CONFIG_TOKEN");
  const res = await fetch(`${API}${p}`, {
    ...init,
    signal: AbortSignal.timeout(15000),
    headers: { authorization: `Bearer ${token}`, "content-type": "application/json" },
  });
  const body = /** @type {any} */ (await res.json());
  if (!body.success) {
    throw new Error(`${init?.method ?? "GET"} ${p}: ${(body.errors ?? []).map((/** @type {any} */ e) => e.message).join("；") || res.status}`);
  }
  return body.result;
}

async function main() {
  const adminEmail = kbs.ADMIN_EMAIL?.trim().toLowerCase();
  const team = kbs.CF_ACCESS_TEAM?.trim();
  if (!adminEmail) throw new Error("kbs0830 的 .env.local 裡沒有 ADMIN_EMAIL");
  if (!team) throw new Error("kbs0830 的 .env.local 裡沒有 CF_ACCESS_TEAM");

  const destinations = PATHS.flatMap((p) => [`${HOST}${p}`, `${HOST}${p}/*`]).map((uri) => ({ type: "public", uri }));
  const policyBody = {
    name: POLICY_NAME,
    decision: "allow",
    include: [{ email_domain: { domain: DOMAIN } }, { email: { email: adminEmail } }],
  };

  const zones = await cf(`/zones?name=${ZONE}`);
  const acc = zones[0]?.account?.id;
  if (!acc) throw new Error(`找不到 ${ZONE}`);
  const idps = /** @type {{ id: string; type: string }[]} */ (await cf(`/accounts/${acc}/access/identity_providers`));
  const google = idps.find((i) => i.type === "google");
  if (!google) throw new Error("找不到 Google 身分提供者");

  const appBody = {
    name: APP_NAME,
    type: "self_hosted",
    domain: `${HOST}${PATHS[0]}`,
    destinations,
    allowed_idps: [google.id],
    auto_redirect_to_identity: true,
    app_launcher_visible: false,
    session_duration: "24h",
  };

  const apps = /** @type {any[]} */ (await cf(`/accounts/${acc}/access/apps`));
  const existing = apps.find((a) => a.name === APP_NAME);
  // 列出同一個主機名稱上的其他 Access 應用程式，確認不會蓋到別人
  const others = apps.filter((a) => a.name !== APP_NAME && JSON.stringify(a.destinations ?? a.domain ?? "").includes(HOST));

  if (dry) {
    console.log("DRY：不改 Cloudflare、不寫檔");
    console.log(`動作：${existing ? "更新既有的" : "新建"} Access 應用程式「${APP_NAME}」`);
    console.log("範圍：", destinations.map((d) => d.uri).join(", "));
    console.log("登入：Google（帳號裡既有的身分提供者），工作階段 24 小時，自動導向登入");
    console.log(`原則「${POLICY_NAME}」：allow ← email 網域 ${DOMAIN} ＋ 站長本人（ADMIN_EMAIL，不印）`);
    console.log(`同主機上的其他 Access 應用程式：${others.length ? others.map((a) => a.name).join("、") : "無"}`);
    console.log(`帳號內 Access 應用程式總數：${apps.length}（不會動到其他的）`);
    console.log("之後會寫入 secrets/controller.env：CF_ACCESS_TEAM、CF_ACCESS_AUD、ADMIN_EMAIL（值不印）");
    return;
  }

  const app = existing
    ? await cf(`/accounts/${acc}/access/apps/${existing.id}`, {
        method: "PUT",
        body: JSON.stringify({
          ...appBody,
          policies: (existing.policies ?? []).map((/** @type {any} */ p, /** @type {number} */ i) => ({ id: p.id, precedence: p.precedence ?? i + 1 })),
        }),
      })
    : await cf(`/accounts/${acc}/access/apps`, { method: "POST", body: JSON.stringify(appBody) });
  console.log(`Access 應用程式：${app.name}（${existing ? "已更新" : "已建立"}）`);

  const pols = /** @type {any[]} */ (await cf(`/accounts/${acc}/access/apps/${app.id}/policies`));
  const have = pols.find((p) => p.name === POLICY_NAME);
  const pol = have
    ? await cf(`/accounts/${acc}/access/apps/${app.id}/policies/${have.id}`, { method: "PUT", body: JSON.stringify({ ...policyBody, precedence: 1 }) })
    : await cf(`/accounts/${acc}/access/apps/${app.id}/policies`, { method: "POST", body: JSON.stringify({ ...policyBody, precedence: 1 }) });
  console.log(`原則：${pol.name}（include = email 網域 ${DOMAIN} ＋ 站長本人）`);

  writeEnvVar(OUT_ENV, "CF_ACCESS_TEAM", team);
  writeEnvVar(OUT_ENV, "CF_ACCESS_AUD", app.aud);
  writeEnvVar(OUT_ENV, "ADMIN_EMAIL", adminEmail);
  console.log("已寫入 secrets/controller.env：CF_ACCESS_TEAM、CF_ACCESS_AUD、ADMIN_EMAIL（值不印；controller 重啟後才讀得到）");
  console.log("範圍：", destinations.map((d) => d.uri).join(", "));
}

main().catch((e) => {
  console.error("失敗：", e.message);
  process.exit(1);
});
