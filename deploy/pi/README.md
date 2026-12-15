# 部署 simulator 到 Raspberry Pi

> 狀態：**2026-12-15 已照這份步驟部署並連上桌機**。服務執行中、開機自動啟動；連線中實體記憶體約 2.2 MB、CPU 約 0.4%；部署前後 `fr24feed` 都是 `connected`、`rx_connected: 1`。在 Pi 上停掉服務後 5.8 秒 controller 判定感知離線（兩台機器各自的時鐘）；重新啟動後 0.7 秒握手完成、1.8 秒恢復在線，握手次數加一。Pi：Raspberry Pi 3 Model B，aarch64，Debian 12，glibc 2.36，可用記憶體約 740 MB。

## 鐵則

- **Pi 上的 FR24 雷達（`fr24feed`）不可受影響。**
- **不要動 Pi 上的 watchdog 與既有服務。** 只新增 `signalforge-simulator`。
- 位址一律用佔位符：`<Pi 的位址>`、`<桌機的區網位址>`。連 Pi 的方式見使用者層級的 skill `kbs-radar-check`。
- 金鑰不進 repo、不印出、不經對話。

## 1. 部署前檢查（記下基準）

在 Pi 上：

```sh
uname -m                              # 預期 aarch64
systemctl list-units --type=service --state=running   # 列服務清單，存起來
ss -lunp | grep 5684                  # 預期沒有輸出（UDP 5684 未占用）
systemctl status fr24feed             # 記下狀態當基準
free -m
```

## 2. 在桌機交叉編譯與準備檔案

```sh
cargo build --release -p signalforge-simulator --target aarch64-unknown-linux-musl
```

- 執行檔：`target/aarch64-unknown-linux-musl/release/signalforge-simulator`（約 2.6 MB）。
- 金鑰：`cargo run -p signalforge-link --bin sf-keygen`（已有 `secrets/` 就不用重產）。
- 取 `secrets/simulator.env`，另外加一行（`controller` 端的位址）：

```
SF_SIM_SERVER=<桌機的區網位址>:5684
```

## 3. 放到 Pi

```sh
# 執行檔
sudo mkdir -p /opt/signalforge
sudo install -m 755 signalforge-simulator /opt/signalforge/signalforge-simulator

# env 檔：root 擁有、權限 600
sudo mkdir -p /etc/signalforge
sudo install -o root -g root -m 600 simulator.env /etc/signalforge/simulator.env

# systemd unit（來自 repo 的 deploy/pi/signalforge-simulator.service）
sudo install -m 644 signalforge-simulator.service /etc/systemd/system/signalforge-simulator.service

sync          # 寫檔後一定要 sync，避免斷電遺失
sudo systemctl daemon-reload
sudo systemctl enable --now signalforge-simulator
```

unit 的資源上限：`Nice=10`、`CPUQuota=30%`、`LimitAS=128M`、`Restart=on-failure`，另有唯讀檔案系統等沙箱設定。**注意**：Pi 的核心預設沒有啟用 memory cgroup，`MemoryMax=128M` 寫了不會生效（`systemctl show` 的 `MemoryCurrent` 是 `[not set]`），所以用不靠 cgroup 的 `LimitAS`；確認方式：`sudo grep 'Max address space' /proc/<PID>/limits`。不要為了這個去改開機參數或重開機。

## 4. 桌機這邊要做的事

- 防火牆放行 **UDP 5684 輸入**（需管理員視窗，請使用者執行，再回查結果）。2026-12-15 使用者已執行：

  ```powershell
  New-NetFirewallRule -DisplayName "SignalForge CoAP-DTLS (UDP 5684, LAN)" -Direction Inbound -Action Allow -Protocol UDP -LocalPort 5684 -RemoteAddress LocalSubnet -Profile Private
  ```

  回查（不需管理員）：`Get-NetFirewallRule -DisplayName "SignalForge*"`。移除：`Remove-NetFirewallRule -DisplayName "SignalForge CoAP-DTLS (UDP 5684, LAN)"`（要管理員）。
- 桌機的區網位址是 DHCP 給的：位址變了，Pi 上 `/etc/signalforge/simulator.env` 的 `SF_SIM_SERVER` 要跟著改，再 `sudo systemctl restart signalforge-simulator`。
- controller 改綁區網位址並重啟：環境變數 `SF__COAP__BIND=0.0.0.0:5684`（預設只綁 `127.0.0.1`）。
- 用自己啟動的 controller：`target\release\signalforge-controller.exe --env-file secrets\controller.env`。

## 5. 部署後檢查

```sh
systemctl status signalforge-simulator      # active (running)
journalctl -u signalforge-simulator -n 50   # 看握手與重連紀錄，不應有金鑰內容
systemctl show signalforge-simulator -p MemoryCurrent -p CPUUsageNSec
top -b -n 1 | head -15                      # CPU 與記憶體
systemctl status fr24feed                   # 仍在線，與部署前基準相同
ss -lunp                                    # 確認沒占用別的埠
```

桌機：`curl -s http://127.0.0.1:8787/api/health`，`sensor.transport` 應顯示 DTLS 1.3；儀表板不再顯示「感知離線」。

## 封包擷取（確認線上只有 DTLS 1.3）

Pi 上**沒有安裝 `tcpdump`**，用 [capture/sniff.py](capture/sniff.py)（Python 的 AF_PACKET，不需安裝套件）擷取，再用 [capture/pcap_check.py](capture/pcap_check.py) 在桌機分析：

```sh
# Pi 上：擷取 30 秒；想錄到握手，就在擷取期間 sudo systemctl restart signalforge-simulator
sudo python3 sniff.py /tmp/sf-cap.pcap 30
# 桌機：把擷取檔取回放到 captures/（已 gitignore，內含區網位址，不可進版控），然後
python3 deploy/pi/capture/pcap_check.py captures/<檔名>.pcap
```

2026-12-15 的結果：在 Pi 的網卡上擷取 29.8 秒、48 個 datagram（含一次完整的重新握手）：明文紀錄只有 ClientHello ×2（第二個帶 cookie）、HelloRetryRequest、ServerHello，`supported_versions` 提供與選定的都只有 `0xFEFC`；其餘全部是 unified header 的密文紀錄；明文的應用資料紀錄 0 筆；`sensors`、`queue`、`event`、`health` 等字串出現 0 次。擷取檔可用 Wireshark 開啟。用完記得刪掉 Pi 上的 `/tmp/sf-cap.pcap`。

## 6. 移除

```sh
sudo systemctl disable --now signalforge-simulator
sudo rm /etc/systemd/system/signalforge-simulator.service
sudo rm -r /opt/signalforge /etc/signalforge
sudo systemctl daemon-reload
sync
systemctl status fr24feed    # 再確認雷達仍在線
```
