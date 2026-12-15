//! 整合測試共用工具：身分配對、快速逾時設定，以及夾在 client 與 server 之間記錄原始位元組的 UDP 轉送器。

#![allow(dead_code)]

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use signalforge_link::dtls::{DtlsConfig, Fingerprint, Identity, Timing};
use tokio::net::UdpSocket;
use tokio::task::JoinHandle;

/// 測試用的快速計時：失敗情境不用等太久。
pub fn fast_timing() -> Timing {
    Timing {
        flight_start_rto: Duration::from_millis(100),
        flight_retries: 3,
        handshake_timeout: Duration::from_secs(4),
    }
}

/// 一對互相釘選的設定：(server 用, client 用)。
pub fn config_pair() -> (DtlsConfig, DtlsConfig) {
    config_pair_with(None, None)
}

/// 同上，但可以故意把某一邊釘成錯的指紋。
///
/// - `server_pin`：server 釘選的「client 指紋」，`None` 為正確值。
/// - `client_pin`：client 釘選的「server 指紋」，`None` 為正確值。
pub fn config_pair_with(
    server_pin: Option<Fingerprint>,
    client_pin: Option<Fingerprint>,
) -> (DtlsConfig, DtlsConfig) {
    let server_id = Identity::generate().unwrap();
    let client_id = Identity::generate().unwrap();
    let server_fp = server_id.fingerprint();
    let client_fp = client_id.fingerprint();
    (
        DtlsConfig::new(server_id, server_pin.unwrap_or(client_fp)).with_timing(fast_timing()),
        DtlsConfig::new(client_id, client_pin.unwrap_or(server_fp)).with_timing(fast_timing()),
    )
}

/// 用 dimpl 的 DTLS 1.3 client 產生第一個 datagram：合法格式、沒有 cookie 的 ClientHello。
///
/// 每次呼叫的 random 與金鑰分享都不同；拿去當偽造來源的洪水封包用（送出後不回應）。
pub fn forge_client_hello(id: &Identity) -> Vec<u8> {
    use dimpl::{Config, Dtls, DtlsCertificate, Output};

    let now = Instant::now();
    let mut dtls = Dtls::new_13(
        Arc::new(Config::default()),
        DtlsCertificate {
            certificate: id.cert_der().to_vec(),
            private_key: id.key_der().to_vec(),
        },
        now,
    );
    dtls.set_active(true);
    dtls.handle_timeout(now).unwrap();
    let mut buf = vec![0u8; 2048];
    loop {
        match dtls.poll_output(&mut buf) {
            Output::Packet(p) => return p.to_vec(),
            Output::BufferTooSmall { needed } => buf.resize(needed, 0),
            Output::Timeout(_) => panic!("dimpl client 沒有送出 ClientHello"),
            _ => {}
        }
    }
}

/// 一個不屬於任何端點的指紋。
pub fn stranger_fingerprint() -> Fingerprint {
    Identity::generate().unwrap().fingerprint()
}

/// datagram 方向。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dir {
    ClientToServer,
    ServerToClient,
}

/// 轉送器抓到的一個 datagram。
#[derive(Debug, Clone)]
pub struct Captured {
    pub dir: Dir,
    pub data: Vec<u8>,
    /// 轉送器故意丟掉了這個 datagram（有記錄，但沒有轉出去）。
    pub dropped: bool,
}

/// 轉送器的丟包規則（兩個方向各一份）。
#[derive(Debug, Default)]
struct Rules {
    /// 接下來要丟幾個 datagram。
    drop_next: [usize; 2],
    /// 全部丟掉。
    blackhole: [bool; 2],
}

impl Rules {
    fn index(dir: Dir) -> usize {
        match dir {
            Dir::ClientToServer => 0,
            Dir::ServerToClient => 1,
        }
    }

    /// 這個方向的下一個 datagram 該不該丟；該丟就順便把計數減一。
    fn should_drop(&mut self, dir: Dir) -> bool {
        let i = Self::index(dir);
        if self.blackhole[i] {
            return true;
        }
        if self.drop_next[i] > 0 {
            self.drop_next[i] -= 1;
            return true;
        }
        false
    }
}

/// UDP 轉送器：client 連到 `addr`，原封不動轉給真正的 server，並記錄每個 datagram。
pub struct Relay {
    pub addr: SocketAddr,
    /// client 位址 → 轉送器連向 server 的 socket（server 眼中的「對端位址」就是這個 socket 的位址）。
    upstreams: Arc<Mutex<HashMap<SocketAddr, Arc<UdpSocket>>>>,
    log: Arc<Mutex<Vec<Captured>>>,
    rules: Arc<Mutex<Rules>>,
    tasks: Arc<Mutex<Vec<JoinHandle<()>>>>,
}

impl Relay {
    /// `duplicate` 為真時，每個 datagram 都送兩次（測重播防護）。
    pub async fn start(server: SocketAddr, duplicate: bool) -> Relay {
        let front = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let addr = front.local_addr().unwrap();
        let log: Arc<Mutex<Vec<Captured>>> = Arc::default();
        let tasks: Arc<Mutex<Vec<JoinHandle<()>>>> = Arc::default();
        let rules: Arc<Mutex<Rules>> = Arc::default();
        let upstreams: Arc<Mutex<HashMap<SocketAddr, Arc<UdpSocket>>>> = Arc::default();

        let main = {
            let (front, log, tasks, rules, upstreams) = (
                front.clone(),
                log.clone(),
                tasks.clone(),
                rules.clone(),
                upstreams.clone(),
            );
            tokio::spawn(async move {
                let mut buf = vec![0u8; 4096];
                loop {
                    let Ok((n, client)) = front.recv_from(&mut buf).await else {
                        continue;
                    };
                    let data = buf[..n].to_vec();
                    let dropped = rules.lock().unwrap().should_drop(Dir::ClientToServer);
                    log.lock().unwrap().push(Captured {
                        dir: Dir::ClientToServer,
                        data: data.clone(),
                        dropped,
                    });
                    let known = upstreams.lock().unwrap().get(&client).cloned();
                    let up = match known {
                        Some(u) => u,
                        None => {
                            let u = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
                            u.connect(server).await.unwrap();
                            upstreams.lock().unwrap().insert(client, u.clone());
                            // 回程：server -> client
                            let (front, log, up2, rules) =
                                (front.clone(), log.clone(), u.clone(), rules.clone());
                            let h = tokio::spawn(async move {
                                let mut buf = vec![0u8; 4096];
                                loop {
                                    let Ok(n) = up2.recv(&mut buf).await else {
                                        continue;
                                    };
                                    let data = buf[..n].to_vec();
                                    let dropped =
                                        rules.lock().unwrap().should_drop(Dir::ServerToClient);
                                    log.lock().unwrap().push(Captured {
                                        dir: Dir::ServerToClient,
                                        data: data.clone(),
                                        dropped,
                                    });
                                    if dropped {
                                        continue;
                                    }
                                    let _ = front.send_to(&data, client).await;
                                    if duplicate {
                                        // 重複的那一份也記錄下來
                                        log.lock().unwrap().push(Captured {
                                            dir: Dir::ServerToClient,
                                            data: data.clone(),
                                            dropped: false,
                                        });
                                        let _ = front.send_to(&data, client).await;
                                    }
                                }
                            });
                            tasks.lock().unwrap().push(h);
                            u
                        }
                    };
                    if dropped {
                        continue;
                    }
                    let _ = up.send(&data).await;
                    if duplicate {
                        log.lock().unwrap().push(Captured {
                            dir: Dir::ClientToServer,
                            data: data.clone(),
                            dropped: false,
                        });
                        let _ = up.send(&data).await;
                    }
                }
            })
        };
        tasks.lock().unwrap().push(main);
        Relay {
            addr,
            upstreams,
            log,
            rules,
            tasks,
        }
    }

    /// server 眼中的對端位址：這個 client 經由轉送器連到 server 時，server 看到的來源位址。
    ///
    /// client 至少要送過一個 datagram（例如連線完成）才查得到。
    pub fn server_side_addr(&self, client: SocketAddr) -> SocketAddr {
        self.upstreams
            .lock()
            .unwrap()
            .get(&client)
            .expect("這個 client 還沒經過轉送器")
            .local_addr()
            .unwrap()
    }

    /// 從「server 眼中那個 client 的位址」直接對 server 注入一個 datagram（不記錄、不受丟包規則影響）。
    ///
    /// server 會把它當成那個 client 送來的；server 的回覆照常經轉送器回到真正的 client。
    pub async fn inject_to_server(&self, client: SocketAddr, data: &[u8]) {
        let up = self
            .upstreams
            .lock()
            .unwrap()
            .get(&client)
            .expect("這個 client 還沒經過轉送器")
            .clone();
        up.send(data).await.unwrap();
    }

    /// 丟掉這個方向接下來的 `n` 個 datagram（只記錄、不轉送）。
    pub fn drop_next(&self, dir: Dir, n: usize) {
        self.rules.lock().unwrap().drop_next[Rules::index(dir)] = n;
    }

    /// 開關：這個方向的 datagram 全部丟掉。
    pub fn set_blackhole(&self, dir: Dir, on: bool) {
        self.rules.lock().unwrap().blackhole[Rules::index(dir)] = on;
    }

    /// 這個方向目前為止抓到幾個 datagram（含被丟掉的）。
    pub fn count(&self, dir: Dir) -> usize {
        self.log
            .lock()
            .unwrap()
            .iter()
            .filter(|c| c.dir == dir)
            .count()
    }

    /// 目前為止抓到的所有 datagram（依到達順序）。
    pub fn captured(&self) -> Vec<Captured> {
        self.log.lock().unwrap().clone()
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        for h in self.tasks.lock().unwrap().iter() {
            h.abort();
        }
    }
}

/// 在位元組序列中找子序列。
pub fn contains_subslice(haystack: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty() && haystack.windows(needle.len()).any(|w| w == needle)
}
