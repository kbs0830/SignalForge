//! 路邊臨停：幹道每個方向 2 條直行車道（外加左轉專用道），其中一個進口在路段中途有一個臨停點，
//! 一部分車（計程車、公車、送貨車）會停下來一段時間再走。
//! 「直接停在車道上 對 停進避車灣」那一題用：兩邊的路口、車流、臨停頻率與停留秒數完全相同，只差停在哪裡。
//! 每個參數的來源與簡化見 `docs/LAB-MODEL.md` 第 15 節；頻率與停留秒數是本專題的假設，沒有出處。

use super::map::{
    ControlKind, CurbStop, Demand, Facility, JunctionKind, LabError, LabMap, LeftPhasing, MapSpec,
    SignalCfg,
};

/// 臨停所在的來向：0＝東向來（往西行駛的幹道進口）。
pub const CURB_ARM: usize = 0;
/// 臨停點（車頭）離停止線的距離（公尺）。**本專題的假設**：放在進口中段，讓排隊有地方長、也留出避車灣的漸變段。
pub const CURB_FROM_LINE_M: f64 = 60.0;
/// 每小時臨停次數。**本專題的假設**，沒有出處（約每分鐘一次，屬於計程車招呼站、公車站旁偏繁忙的情況）。
pub const CURB_PER_HOUR: f64 = 60.0;
/// 每次停留秒數。**本專題的假設**，沒有出處（上下客約 20 秒）。
pub const CURB_DWELL_S: f64 = 20.0;
/// 100% 的每個進口流量（veh/h）：幹道（東西向）與次要道路（南北向）。
/// 取法見 LAB-MODEL.md §15.3：先把沒有臨停的路口流量逐步加大、量出 600 秒內最多通過約 340 輛（四個進口合計），
/// 100% 取其中約七成多（與六岔路口題目相同的規則）。量出來再取整的值，不是公式。
pub const CURB_MAJOR_VPH: f64 = 600.0;
pub const CURB_MINOR_VPH: f64 = 250.0;
/// 避車灣的停車格數。**本專題假設**。
pub const CURB_BAY_SLOTS: u32 = 3;
/// 進口段長度（公尺）。
pub const CURB_APPROACH_M: f64 = 150.0;

/// 幹道每個方向的直行車道數（主要情境：一條，臨停車後面的直行車繞不過去）。
pub const CURB_THROUGH_LANES: u8 = 1;

/// 避車灣題目的路口與 100% 車流。`bay`＝`true` 是停進避車灣，`false` 是直接停在外側車道上。
/// 臨停次數與停留秒數可以調（單位：次／小時、秒），給測試與敏感度分析用。
pub fn curb_junction_with(
    bay: bool,
    per_hour: f64,
    dwell_s: f64,
) -> Result<(LabMap, Demand), LabError> {
    curb_junction_lanes(bay, CURB_THROUGH_LANES, per_hour, dwell_s)
}

/// 同上，幹道每個方向的直行車道數也可以指定（兩車道對照用）。
pub fn curb_junction_lanes(
    bay: bool,
    through_lanes: u8,
    per_hour: f64,
    dwell_s: f64,
) -> Result<(LabMap, Demand), LabError> {
    let spec = MapSpec {
        kind: JunctionKind::Cross,
        control: ControlKind::Signal,
        major_through_lanes: through_lanes,
        minor_through_lanes: 1,
        left_lanes: 1,
        left_offset: true,
        signal: SignalCfg {
            left: LeftPhasing::Protected,
            ..SignalCfg::default()
        },
        major_vph: CURB_MAJOR_VPH,
        minor_vph: CURB_MINOR_VPH,
        approach_len_m: CURB_APPROACH_M,
        facility: Facility {
            aligned_median: true,
            curb_stop: Some(CurbStop {
                arm: CURB_ARM,
                from_line_m: CURB_FROM_LINE_M,
                per_hour,
                dwell_s,
                bay,
                bay_slots: CURB_BAY_SLOTS,
            }),
            ..Facility::default()
        },
        ..MapSpec::default()
    };
    let (mut map, demand) = spec.build()?;
    map.name = if bay {
        "停進避車灣".into()
    } else {
        "直接停在車道上".into()
    };
    Ok((map, demand))
}

/// 預設的臨停頻率與停留秒數。
pub fn curb_junction(bay: bool) -> (LabMap, Demand) {
    curb_junction_with(bay, CURB_PER_HOUR, CURB_DWELL_S)
        .unwrap_or_else(|e| unreachable!("避車灣路口的規格固定，不應驗證失敗：{e:?}"))
}
