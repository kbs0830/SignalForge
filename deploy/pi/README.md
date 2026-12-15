# 部署 simulator 到 Raspberry Pi

> 狀態：**步驟已備好，尚未在 Pi 上執行過**。Pi 唯讀檢查結果：Raspberry Pi 3 Model B，aarch64，Debian 12，glibc 2.36，可用記憶體約 740 MB，UDP 5684 未占用，`fr24feed` 執行中且已連線。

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

unit 的資源上限：`Nice=10`、`CPUQuota=30%`、`MemoryMax=128M`、`Restart=on-failure`，另有唯讀檔案系統等沙箱設定。

## 4. 桌機這邊要做的事

- 防火牆放行 **UDP 5684 輸入**（需管理員視窗，請使用者執行，再回查結果）。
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

可選（尚未做）：在 Pi 上用 `tcpdump -i any -n -w <檔案> udp port 5684` 擷取，確認線上只有 DTLS 紀錄、沒有明文。

## 6. 移除

```sh
sudo systemctl disable --now signalforge-simulator
sudo rm /etc/systemd/system/signalforge-simulator.service
sudo rm -r /opt/signalforge /etc/signalforge
sudo systemctl daemon-reload
sync
systemctl status fr24feed    # 再確認雷達仍在線
```
