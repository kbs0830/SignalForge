//! 路口實驗室的操作紀錄：把使用者在實驗室的操作送給後端寫進稽核紀錄。
//!
//! - 已登入（操作員、站長）送 `POST /api/admin/lab/log`（紀錄帶帳號）；訪客與還沒查到登入狀態時送
//!   `POST /api/lab/log`（紀錄寫「訪客」）。只送白名單內容：動作種類、題目 id、數值，沒有自由文字。
//! - 連續操作合併：操作先放進佇列，安靜 [`QUIET_MS`] 毫秒後才一次送出；同一種動作只留最後一筆
//!   （連按車流量「＋」只送最後的百分比），佇列最多 [`MAX_QUEUE`] 筆。
//! - 送失敗（被限流、被停用、斷線）一律吞掉：不影響實驗室操作、不顯示錯誤。
//! - 不含任何畫面或模擬邏輯：呼叫端只要在操作處加一行 `oplog::xxx(..)`。

use std::cell::{Cell, RefCell};
use std::time::Duration;

use gloo_net::http::Request;
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde::Serialize;

use crate::session::Role;
use crate::state::Sig;

/// 最後一次操作之後安靜多久才送出。
const QUIET_MS: u64 = 1500;
/// 佇列上限（超過丟最舊的）。
const MAX_QUEUE: usize = 6;

const ADMIN_PATH: &str = "/api/admin/lab/log";
const PUBLIC_PATH: &str = "/api/lab/log";

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Item {
    pub action: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub topic: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<f64>,
}

thread_local! {
    static SIG: Cell<Option<Sig>> = const { Cell::new(None) };
    static QUEUE: RefCell<Vec<Item>> = const { RefCell::new(Vec::new()) };
    static GEN: Cell<u32> = const { Cell::new(0) };
}

/// 把新的一筆放進佇列：同一種動作只留最後一筆（舊的拿掉、新的排到最後，順序仍照操作先後）。
pub fn push_item(queue: &mut Vec<Item>, item: Item) {
    queue.retain(|q| q.action != item.action);
    queue.push(item);
    while queue.len() > MAX_QUEUE {
        queue.remove(0);
    }
}

/// 實驗室頁面載入時呼叫一次：記下登入狀態的來源。
pub fn init() {
    SIG.set(use_context::<Sig>());
}

fn record(item: Item) {
    QUEUE.with_borrow_mut(|q| push_item(q, item));
    let gen_now = GEN.get().wrapping_add(1);
    GEN.set(gen_now);
    set_timeout(
        move || {
            if GEN.get() == gen_now {
                flush();
            }
        },
        Duration::from_millis(QUIET_MS),
    );
}

fn flush() {
    let items = QUEUE.take();
    if items.is_empty() {
        return;
    }
    // 登入狀態還沒確定（或沒有 Sig）一律當訪客
    let logged_in = SIG
        .get()
        .is_some_and(|s| s.session.get_untracked().role != Role::Anonymous);
    spawn_local(async move {
        for item in items {
            send(&item, logged_in).await;
        }
    });
}

async fn send(item: &Item, logged_in: bool) {
    let (path, header) = if logged_in {
        (ADMIN_PATH, "x-signalforge-admin")
    } else {
        (PUBLIC_PATH, "x-signalforge-lab")
    };
    let req = Request::post(path)
        .header(header, "1")
        .cache(web_sys::RequestCache::NoStore)
        .redirect(web_sys::RequestRedirect::Manual)
        .json(item);
    if let Ok(req) = req {
        let _ = req.send().await; // 失敗不處理
    }
}

fn plain(action: &'static str) -> Item {
    Item {
        action,
        topic: None,
        value: None,
    }
}

/// 選題目（`id` 是題目的 id，例如 `curb_bay`）。
pub fn topic(id: &str) {
    record(Item {
        action: "topic",
        topic: Some(id.to_owned()),
        value: None,
    });
}

/// 車流離峰／平常／尖峰鈕（依對應的百分比 50／100／130 分辨）。
pub fn flow_preset(pct: u32) {
    record(plain(match pct {
        50 => "flow_off_peak",
        130 => "flow_peak",
        _ => "flow_normal",
    }));
}

/// 用 ＋／－ 調車流量百分比。
pub fn flow_pct(pct: u32) {
    record(Item {
        action: "flow_pct",
        topic: None,
        value: Some(f64::from(pct)),
    });
}

pub fn speed(v: f64) {
    record(Item {
        action: "speed",
        topic: None,
        value: Some(v),
    });
}

/// 暫停（`paused` 為真）或繼續。
pub fn pause(paused: bool) {
    record(plain(if paused { "pause" } else { "resume" }));
}

pub fn restart() {
    record(plain("restart"));
}

/// 自訂題目改設定（套用自己設計的路口、或「自己選」換了模板）。
pub fn custom() {
    record(plain("custom"));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn it(a: &'static str, v: Option<f64>) -> Item {
        Item {
            action: a,
            topic: None,
            value: v,
        }
    }

    #[test]
    fn 連續調整只留最後一筆_順序照操作先後() {
        let mut q = Vec::new();
        for pct in [110, 120, 130, 140] {
            push_item(&mut q, it("flow_pct", Some(f64::from(pct))));
        }
        assert_eq!(q.len(), 1);
        assert_eq!(q[0].value, Some(140.0));
        push_item(&mut q, it("speed", Some(4.0)));
        push_item(&mut q, it("flow_pct", Some(150.0)));
        let order: Vec<_> = q.iter().map(|i| i.action).collect();
        assert_eq!(order, ["speed", "flow_pct"]);
    }

    #[test]
    fn 佇列有上限_丟最舊的() {
        let mut q = Vec::new();
        for a in [
            "topic",
            "speed",
            "pause",
            "restart",
            "custom",
            "flow_pct",
            "flow_normal",
            "resume",
        ] {
            push_item(&mut q, it(a, None));
        }
        assert_eq!(q.len(), MAX_QUEUE);
        assert_eq!(q[0].action, "pause");
        assert_eq!(q.last().unwrap().action, "resume");
    }

    #[test]
    fn 只序列化白名單欄位() {
        let j = serde_json::to_string(&it("speed", Some(32.0))).unwrap();
        assert_eq!(j, r#"{"action":"speed","value":32.0}"#);
        let j = serde_json::to_string(&Item {
            action: "topic",
            topic: Some("curb_bay".into()),
            value: None,
        })
        .unwrap();
        assert_eq!(j, r#"{"action":"topic","topic":"curb_bay"}"#);
    }
}
