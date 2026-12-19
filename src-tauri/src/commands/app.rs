use crate::transport_gate::TransportGate;
use std::sync::Arc;

/// 等待提示不見了（Keep open、使用者發起的操作、失敗句蓋過去、打開全窗對話框…）：取消那一輪的自動關。
/// 只清同一輪，過期的取消不會清掉新一輪
#[tauri::command(rename_all = "snake_case")]
pub fn app_cancel_close(gate: tauri::State<Arc<TransportGate>>, close_id: u64) {
    gate.cancel_close(close_id);
}

/// 前端確認自動關（站牌還是那一輪的等待提示）：後端在鎖裡重查——同一輪、傳輸與 clone 都結束、還沒決定結束——才結束
#[tauri::command(rename_all = "snake_case")]
pub fn app_close_now(gate: tauri::State<Arc<TransportGate>>, close_id: u64) {
    gate.close_now(close_id);
}
