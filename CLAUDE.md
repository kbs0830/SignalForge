# SignalForge — 給 Claude 的專案指示

智慧紅綠燈期末專題，全棧 Rust。報告 **2026-12-22**，demo 影片與投影片 **12-21 前**寄老師。

## 先讀這些

- [docs/SPEC.md](docs/SPEC.md)：最終規格 v6，**唯一依據**。規格與其他文件衝突時以規格為準。
- [docs/PLAN.md](docs/PLAN.md)：施工順序、每階段驗證方式、進度、規格沒寫死而在施工時補上的定案。每完成一階段就更新這份的進度與勾選。
- [docs/TECH-VERSIONS.md](docs/TECH-VERSIONS.md)：技術版本＋特色對照表，是規格要求的交付物，加依賴或升版時同步更新。

## 不可違反

- **禁止 WebSocket、禁止 MQTT。** 即時推播一律 SSE，裝置段一律 CoAP。
- **不做保底降級。** CoAP 必須走 DTLS 1.3 ＋ CBOR，不留明文或 JSON 路徑。遇到做不到的地方，回報阻礙與證據，不可默默降成 DTLS 1.2 或明文。
- **實驗數字以實際執行為準**，不可編造、不可挑種子美化。智慧模式在某情境沒有優勢就如實寫。
- **儀表板的效能數字全部實測**（推播延遲、幀率、運算耗時），不可寫死。
- **機密不進 repo、不經對話。** DTLS 金鑰、管理 token、Tunnel 憑證由使用者設在環境變數或 Cloudflare 後台。需要產生金鑰時寫到 `secrets/`（已 gitignore），不要印出內容。
- **Pi 上的 FR24 雷達服務不可受影響。** 動 systemd 前先列服務清單、確認 UDP 5684 沒被占用；部署後確認雷達上傳沒中斷。
- **`POST /api/experiments/run` 必須驗證或關閉。** 前台控制端點要登入才能用（2026-12-17 使用者改定，取代原本的「展示期間不驗 token」）：外部請求一律走 `/api/admin/control/*`（Cloudflare Access 驗證，每次操作記錄帳號），舊的 `/api/control/*` 只剩本機可用。20 秒冷卻照舊；限流在登入後改成每帳號計算。
- **帳號不可出現在公開端點與公開頁面**（學校信箱等於學號）：`/api/state`、`/api/stream`、`/api/health`、首頁都不寫帳號，只有登入後的後台看得到。
- 桌機上有 kbs0830 正式站在跑。Tunnel 另開獨立的，不要動正式站既有的 cloudflared 設定。

## 版本政策

- 全部用最新**穩定版**，不用預覽版（例如 Leptos 0.9.0-rc 不用）。加依賴前先查 crates.io 的最新穩定版，不要憑記憶寫版號。
- `Cargo.lock` 入版控。
- 不抄舊教學的 deprecated API；不確定寫法就查該版本的官方文件（docs.rs）。

## 機器

| | 角色 | 架構 |
|---|---|---|
| 桌機 | controller 正式執行、Tunnel 出口 | Windows 11 x64 |
| 筆電 A14 | 外出開發、報告當天離線備援（controller ＋ simulator 都在本機跑） | Windows 11 ARM64 |
| Raspberry Pi | 感知層模擬器，與 FR24 雷達共存 | 已確認：Pi 3 Model B，aarch64（Debian 12，glibc 2.36），可用記憶體約 740 MB；用 `aarch64-unknown-linux-musl` 靜態連結 |

- 桌機的 Claude Code 沒有管理員權限：裝 Build Tools、開防火牆、匯入工作排程要請使用者用管理員視窗執行，再回查結果。
- repo 裡不要寫死任何一台的使用者路徑，也不要寫 Pi 與桌機的位址（用 `<Pi 的位址>`、`<桌機的區網位址>` 佔位）。
- 連 Pi 的方式見使用者層級的 skill `kbs-radar-check`。

## 完成的定義

「做好了」之前要實際跑過，不是只改完檔案：

1. `cargo fmt --all`、`cargo clippy -p signalforge-shared -p signalforge-controller -p signalforge-link -p signalforge-simulator --all-targets -- -D warnings`、`cargo test -p signalforge-shared -p signalforge-controller -p signalforge-link -p signalforge-simulator`（shell 裡 cargo 不在 PATH，要先補，見 skill）
2. 動到 API 就實際打一次；動到畫面就實際開瀏覽器看（桌機與手機尺寸都要）
3. 動到 CoAP 就實際跑兩個行程互通：先 `cargo run -p signalforge-link --bin sf-keygen`（金鑰已存在就不用），再 `cargo build --release -p signalforge-controller -p signalforge-simulator`，分別用 `--env-file secrets\controller.env`、`--env-file secrets\simulator.env` 啟動，看 `curl -s http://127.0.0.1:8787/api/health` 的 `sensor.transport`；停掉再重開 simulator，確認自動重連

`dashboard` 只編 WASM，不在 `default-members`，用 Trunk 建置；它的檢查另外跑，指令在 skill。

每階段回報三件事：**做了什麼、如何驗證、剩什麼**。

## 派工

使用者明確要求（費用考量）：

- 寫程式與成段文件，預設派**便宜模型的子代理**（sonnet；機械性改動可用 haiku）。
- 主 session 只負責拆工作、寫 brief、審查、實際驗證（跑測試、打 API、看畫面）。
- 幾行的小修正才自己動手。

## 其他

- Pi 連線、Tunnel、網站設定遇到問題，先參考使用者的 kbs0830.com 專案（**只讀**，那是正式站，不要改）。
- 編譯、測試、啟動、打 API、建置儀表板的實際指令與注意事項在專案 skill `signalforge-dev`（`.claude/skills/signalforge-dev/SKILL.md`）。
- 不要用的埠：3000、3100、3200–3299（同一台桌機上 kbs0830 正式站與它的測試站在用）。

## 語言

文件、程式碼註解、commit 訊息都用繁體中文；識別字用英文。
