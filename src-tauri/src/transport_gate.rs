//! push / pull 移出主執行緒之後，程式結束與關視窗要等該等的、只切該切的。
//!
//! - ⌘Q / Dock（`RunEvent::Exit`）擋不下來：在那裡等在跑的 push / pull 跑完（寫本機的部分照寫完）
//! - 關視窗擋得下來：第一次擋下、站牌顯示等待提示；傳輸與 clone 都成功結束就自動關（前端確認）；提示還在時
//!   再按一次立刻結束，但只切網路段，寫本機的寫完才結束
//! - 連點兩下關閉當成一下（防手震）
//!
//! 純邏輯：送事件、叫回視窗、結束程式經 `GateOutput` 注入，按關閉的時刻由呼叫端傳入，測試不用 AppHandle、不用睡。
//!
//! 前提：`tauri-runtime-wry` 沒開 `tracing` feature。開了的話 `eval_script` 改成等主執行緒回覆，⌘Q 時背景執行緒
//! 的 emit 會跟 `on_exit` 裡的等待互卡（檢查法：Cargo.lock 裡 `tauri-runtime-wry` 的依賴沒有 `tracing`）。
//! 持鎖的一方都不等別人：emit 與 `exit` 都不等主執行緒，`on_exit` 等的時候（`Condvar::wait`）放掉鎖。

use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, UserAttentionType};

use crate::error::{KiraError, Result};

/// 關閉鈕與 ⌘W 跟上一次擋下相隔未滿這麼久的，當成同一下：雙擊的兩下落在這之內（macOS 預設的雙擊間隔
/// 0.5 秒、Windows 500ms、GTK 400ms）。讀完提示再按的人兩下隔得遠超過它。不讀系統設定：三個平台要各寫一段
pub const CLOSE_DEBOUNCE: Duration = Duration::from_millis(500);

const CLOSE_PENDING_EVENT: &str = "transport:close-pending";
const CLOSE_READY_EVENT: &str = "transport:close-ready";
const CLOSE_CANCELLED_EVENT: &str = "transport:close-cancelled";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    Push,
    Pull,
    Clone,
}

impl Op {
    pub fn name(self) -> &'static str {
        match self {
            Op::Push => "push",
            Op::Pull => "pull",
            Op::Clone => "clone",
        }
    }
}

/// 守衛 drop 時的結果。預設是失敗：提早 return 與 panic 都算
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Failed,
    Succeeded,
    /// 使用者取消的 clone：取消是讓 app 能關的動作，不取消自動關
    Cancelled,
}

#[derive(Debug, PartialEq, Eq)]
pub enum CloseDecision {
    Allow,
    Block,
    /// 立刻結束、但還在寫本機：不放行，藏起視窗，寫完由閘結束程式
    Hide,
}

/// 閘對外做的事。正式版是 `AppOutput`；測試換成記錄呼叫的實作
pub trait GateOutput: Send + Sync {
    fn close_pending(&self, close_id: u64);
    fn close_ready(&self, close_id: u64);
    fn close_cancelled(&self, op: Op);
    fn raise_window(&self);
    fn exit(&self);
}

#[derive(Default)]
struct State {
    /// 已登記、還沒結束的 push / pull：從登記到 IPC 結果備好（含排隊等 write_lock、含 settle）
    running: usize,
    /// 正在寫本機的：pull 從 fetch 之後到結束、push 寫 upstream 設定的那段
    writing: usize,
    /// 在跑的 clone：只影響自動關（關視窗與 ⌘Q 不等 clone，被切斷時 dest 留半個 .git，跟以前一樣）
    clones: usize,
    /// 程式已決定結束（Exit 開始、放行關閉、確認自動關）。只有一個視窗、不擋 ExitRequested，設了就一定會結束
    stopping: bool,
    /// 結束時網路段不等：等待中的關閉又按一次，或等待提示亮著時 Exit 開始
    quit_now: bool,
    /// 立刻結束時還在寫本機、視窗已藏起來：最後一個寫本機的結束時由閘結束程式
    exit_after_writing: bool,
    /// 第一次關閉被擋下、等著自動關：這一輪的序號
    close_pending: Option<u64>,
    last_close_id: u64,
    /// 上一次擋下關閉的時刻（開新一輪的與被防手震吃掉的都算）。只給防手震用，不隨待關清掉
    last_blocked_at: Option<Instant>,
}

pub struct TransportGate {
    state: Mutex<State>,
    changed: Condvar,
    output: OnceLock<Box<dyn GateOutput>>,
}

impl TransportGate {
    pub fn new() -> Self {
        Self {
            state: Mutex::new(State::default()),
            changed: Condvar::new(),
            output: OnceLock::new(),
        }
    }

    /// setup 裡接上 AppHandle（manage 時還沒有）。只接一次
    pub fn set_output(&self, output: Box<dyn GateOutput>) {
        let _ = self.output.set(output);
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap()
    }

    fn out(&self) -> Option<&dyn GateOutput> {
        self.output.get().map(|o| o.as_ref())
    }

    /// 登記一次 push / pull：async 層、spawn_blocking 之前（IPC 收下到背景工作開始之間按 ⌘Q 也算得到它）
    pub fn register(self: &Arc<Self>, op: Op) -> Result<TransferGuard> {
        let mut s = self.lock();
        if s.stopping || s.quit_now {
            return Err(KiraError::Cancelled);
        }
        s.running += 1;
        Ok(TransferGuard {
            gate: Arc::clone(self),
            op,
            outcome: Outcome::Failed,
        })
    }

    /// 拿到 write_lock 之後（blocking 執行緒）：排隊的期間程式決定結束了，就別碰 repo、也不多等一整趟傳輸
    pub fn proceed(&self) -> Result<()> {
        let s = self.lock();
        if s.stopping || s.quit_now {
            Err(KiraError::Cancelled)
        } else {
            Ok(())
        }
    }

    /// 進寫本機段（pull：fetch 之後；push：寫 upstream 設定之前）。只有選了立刻結束才不准寫；⌘Q 照寫，
    /// `on_exit` 等它寫完——寫一半的 checkout 會讓工作目錄與分支對不上，之後連 Pull 都按不了
    pub fn enter_local(self: &Arc<Self>) -> Result<WriteGuard> {
        let mut s = self.lock();
        if s.quit_now {
            return Err(KiraError::Cancelled);
        }
        s.writing += 1;
        Ok(WriteGuard {
            gate: Arc::clone(self),
        })
    }

    /// clone 准入（git_clone_start，動到目的地之前）：已決定結束就不開始；開始 clone = 使用者要繼續做事，
    /// 清掉待關。跟自動關檢查在同一把鎖：准入與確認交錯時，不是「准入、待關清掉」就是「已決定結束、准入失敗」
    pub fn admit_clone(self: &Arc<Self>) -> Result<CloneGuard> {
        let mut s = self.lock();
        if s.stopping {
            return Err(KiraError::Cancelled);
        }
        s.clones += 1;
        s.close_pending = None;
        Ok(CloneGuard {
            gate: Arc::clone(self),
            outcome: Outcome::Failed,
        })
    }

    /// 傳輸或 clone 結束（守衛 drop）
    fn end(&self, op: Op, outcome: Outcome) {
        let mut s = self.lock();
        match op {
            Op::Clone => s.clones -= 1,
            Op::Push | Op::Pull => s.running -= 1,
        }
        // 有一個失敗就取消自動關：視窗留著、前端把等待提示換成失敗句，不讓使用者以為推上去了
        if outcome == Outcome::Failed && s.close_pending.take().is_some() {
            if let Some(out) = self.out() {
                out.close_cancelled(op);
            }
        }
        self.check_auto_close(&s);
        self.changed.notify_all();
    }

    /// 全部結束、還在等著關、還沒決定結束 → 請前端確認。不直接結束：前端還沒處理的失敗要先讓它看到
    /// （失敗的 close-cancelled 與 close-ready 都在這把鎖裡送出，背景執行緒的 emit 先進先出）
    fn check_auto_close(&self, s: &State) {
        if s.running == 0 && s.clones == 0 && !s.stopping {
            if let (Some(close_id), Some(out)) = (s.close_pending, self.out()) {
                out.close_ready(close_id);
            }
        }
    }

    /// 按關閉（CloseRequested，主執行緒）。`now` 是 handler 執行的時刻：防手震用，gate 不自己讀時鐘
    pub fn on_close_requested(&self, now: Instant) -> CloseDecision {
        let mut s = self.lock();
        if s.stopping {
            // 已經藏起視窗、等寫完由閘結束：之後的關閉（連按、hide 生效前就排著的事件）也不放行，
            // 否則 RunEvent::Exit 在主執行緒上等寫完、視窗凍在畫面上
            if s.exit_after_writing && s.writing > 0 {
                return CloseDecision::Hide;
            }
            return CloseDecision::Allow;
        }
        // 防手震擺在 running == 0 之前、不隨待關清掉：兩下之間傳輸剛好失敗（待關已清）時，後一下也擋下——
        // 否則只剩那個傳輸時直接放行（失敗句沒人看到），還有別的在跑時開新的一輪、等待提示蓋掉失敗句
        if let Some(last) = s.last_blocked_at {
            if now.duration_since(last) < CLOSE_DEBOUNCE {
                s.last_blocked_at = Some(now);
                return CloseDecision::Block;
            }
        }
        if s.running == 0 {
            s.stopping = true;
            return CloseDecision::Allow;
        }
        if s.close_pending.take().is_some() {
            // 等待中的關閉又按一次：立刻結束，只切網路段
            s.quit_now = true;
            s.stopping = true;
            // 還在寫本機：放行的話 RunEvent::Exit 在主執行緒上等它寫完，視窗要等事件迴圈結束才收（藏也送不出去），
            // 沒有反應的視窗掛在畫面上直到寫完，讓人想強制結束、checkout 反而寫一半。改成不放行、藏起視窗，
            // 最後一個寫本機的結束時由閘結束程式（WriteGuard 的 drop）
            if s.writing > 0 {
                s.exit_after_writing = true;
                return CloseDecision::Hide;
            }
            return CloseDecision::Allow;
        }
        s.last_close_id += 1;
        let close_id = s.last_close_id;
        s.close_pending = Some(close_id);
        s.last_blocked_at = Some(now);
        if let Some(out) = self.out() {
            // 先送提示、再叫回視窗：視窗回到前面時提示已經送出
            out.close_pending(close_id);
            out.raise_window();
        }
        CloseDecision::Block
    }

    /// 等待提示不見了（Keep open、使用者發起的操作、失敗句蓋過去…）：只清同一輪，過期的取消不會清掉新一輪
    pub fn cancel_close(&self, close_id: u64) {
        let mut s = self.lock();
        if s.close_pending == Some(close_id) {
            s.close_pending = None;
        }
    }

    /// 前端確認自動關（站牌還是那一輪的等待提示）：在鎖裡重查才結束。用 exit、不關視窗：不再走一次 CloseRequested
    pub fn close_now(&self, close_id: u64) {
        let mut s = self.lock();
        if s.close_pending == Some(close_id) && s.running == 0 && s.clones == 0 && !s.stopping {
            s.close_pending = None;
            s.stopping = true;
            if let Some(out) = self.out() {
                out.exit();
            }
        }
    }

    /// RunEvent::Exit（主執行緒，⌘Q / Dock / 放行最後一個視窗之後）：擋不下來，就在這裡等。不設上限：網路掛住時
    /// 一直等（逾時另案）；不看防手震：⌘Q 跟關閉是兩種手勢，不是同一下手滑
    pub fn on_exit(&self) {
        let mut s = self.lock();
        s.stopping = true;
        // 等待提示亮著時按 ⌘Q = 立刻結束：提示說「再關一次立刻結束」，照字面按 ⌘Q 的人不能反而凍住等到底
        if s.close_pending.take().is_some() {
            s.quit_now = true;
        }
        let busy = |s: &State| {
            if s.quit_now {
                s.writing > 0
            } else {
                s.running > 0
            }
        };
        while busy(&s) {
            s = self.changed.wait(s).unwrap();
        }
    }
}

/// 一次 push / pull 從登記到 IPC 結果備好。留在 async 層、撐到 settle 結束：settle 期間畫面還是 Pushing…，
/// 守衛先放掉的話這時按關閉會直接結束、失敗永遠不顯示
#[must_use]
pub struct TransferGuard {
    gate: Arc<TransportGate>,
    op: Op,
    outcome: Outcome,
}

impl TransferGuard {
    pub fn succeed(&mut self) {
        self.outcome = Outcome::Succeeded;
    }
}

impl Drop for TransferGuard {
    fn drop(&mut self) {
        self.gate.end(self.op, self.outcome);
    }
}

/// 寫本機段。要活到寫完：綁成具名變數（`let _local = …`），寫成 `let _ = …` 會立刻 drop、writing 歸零，
/// 立刻結束就又切得到 checkout
#[must_use]
pub struct WriteGuard {
    gate: Arc<TransportGate>,
}

impl Drop for WriteGuard {
    fn drop(&mut self) {
        let mut s = self.gate.lock();
        s.writing -= 1;
        if s.exit_after_writing && s.writing == 0 {
            if let Some(out) = self.gate.out() {
                out.exit();
            }
        }
        self.gate.changed.notify_all();
    }
}

/// 一次 clone 從准入到背景工作結束：move 進背景工作；准入之後提早 return 的話在 git_clone_start 裡就 drop
#[must_use]
pub struct CloneGuard {
    gate: Arc<TransportGate>,
    outcome: Outcome,
}

impl CloneGuard {
    pub fn set_outcome(&mut self, outcome: Outcome) {
        self.outcome = outcome;
    }
}

impl Drop for CloneGuard {
    fn drop(&mut self) {
        self.gate.end(Op::Clone, self.outcome);
    }
}

#[derive(Clone, Serialize)]
struct CloseIdPayload {
    close_id: u64,
}

#[derive(Clone, Serialize)]
struct CloseCancelledPayload {
    op: &'static str,
}

/// 正式版：事件送到 webview、視窗叫到前面、結束程式
pub struct AppOutput(pub AppHandle);

impl GateOutput for AppOutput {
    fn close_pending(&self, close_id: u64) {
        let _ = self
            .0
            .emit(CLOSE_PENDING_EVENT, CloseIdPayload { close_id });
    }

    fn close_ready(&self, close_id: u64) {
        let _ = self.0.emit(CLOSE_READY_EVENT, CloseIdPayload { close_id });
    }

    fn close_cancelled(&self, op: Op) {
        let _ = self.0.emit(
            CLOSE_CANCELLED_EVENT,
            CloseCancelledPayload { op: op.name() },
        );
    }

    fn raise_window(&self) {
        // Windows / Linux 從工作列關掉最小化的視窗時，不叫回來就看不到等待提示，再點一次就變立刻結束。
        // set_focus 一律回 Ok、判斷不了有沒有拿到焦點，所以同時請系統提醒使用者
        if let Some(window) = self.0.get_webview_window("main") {
            let _ = window.unminimize();
            let _ = window.show();
            let _ = window.set_focus();
            let _ = window.request_user_attention(Some(UserAttentionType::Informational));
        }
    }

    fn exit(&self) {
        self.0.exit(0);
    }
}

#[cfg(test)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Peek {
    pub running: usize,
    pub writing: usize,
    pub clones: usize,
    pub stopping: bool,
    pub quit_now: bool,
    pub close_pending: Option<u64>,
}

#[cfg(test)]
impl TransportGate {
    pub(crate) fn peek(&self) -> Peek {
        let s = self.lock();
        Peek {
            running: s.running,
            writing: s.writing,
            clones: s.clones,
            stopping: s.stopping,
            quit_now: s.quit_now,
            close_pending: s.close_pending,
        }
    }
}

#[cfg(test)]
pub(crate) mod testkit {
    use super::*;

    /// 依先後記下閘對外做的每件事
    pub(crate) struct Recorder(pub Arc<Mutex<Vec<String>>>);

    impl Recorder {
        fn push(&self, call: String) {
            self.0.lock().unwrap().push(call);
        }
    }

    impl GateOutput for Recorder {
        fn close_pending(&self, close_id: u64) {
            self.push(format!("pending:{close_id}"));
        }
        fn close_ready(&self, close_id: u64) {
            self.push(format!("ready:{close_id}"));
        }
        fn close_cancelled(&self, op: Op) {
            self.push(format!("cancelled:{}", op.name()));
        }
        fn raise_window(&self) {
            self.push("raise".to_string());
        }
        fn exit(&self) {
            self.push("exit".to_string());
        }
    }

    pub(crate) type Log = Arc<Mutex<Vec<String>>>;

    pub(crate) fn gate() -> (Arc<TransportGate>, Log) {
        let log: Log = Arc::new(Mutex::new(Vec::new()));
        let gate = Arc::new(TransportGate::new());
        gate.set_output(Box::new(Recorder(Arc::clone(&log))));
        (gate, log)
    }

    pub(crate) fn calls(log: &Log) -> Vec<String> {
        log.lock().unwrap().clone()
    }
}

#[cfg(test)]
mod tests {
    use super::testkit::{calls, gate};
    use super::*;
    use std::sync::mpsc;
    use std::thread;

    /// 判定「等住了」：該立刻回來的不會拖這麼久
    const WAIT: Duration = Duration::from_millis(200);
    /// 判定「回來了」：該回來的一定在這之內（等住的要拖到守衛放掉才回來）
    const LONG: Duration = Duration::from_secs(5);

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    /// 背景執行緒跑 on_exit；回來時送出當下的 running
    fn exit_in_background(
        g: &Arc<TransportGate>,
    ) -> (mpsc::Receiver<usize>, thread::JoinHandle<()>) {
        let (tx, rx) = mpsc::channel();
        let g = Arc::clone(g);
        let h = thread::spawn(move || {
            g.on_exit();
            let _ = tx.send(g.peek().running);
        });
        (rx, h)
    }

    fn exited(log: &testkit::Log) -> bool {
        calls(log).iter().any(|c| c == "exit")
    }

    #[test]
    fn exit_waits_until_every_transfer_ends() {
        let (g, _) = gate();
        let push = g.register(Op::Push).unwrap();
        let (rx, h) = exit_in_background(&g);
        let early = rx.recv_timeout(WAIT);
        drop(push);
        assert!(
            early.is_err(),
            "Exit returned while a push still ran: {early:?}"
        );
        assert_eq!(rx.recv_timeout(LONG), Ok(0));
        h.join().unwrap();
    }

    #[test]
    fn registering_after_exit_began_is_cancelled() {
        let (g, _) = gate();
        // 沒有傳輸：馬上回來，已決定結束
        g.on_exit();
        assert!(matches!(g.register(Op::Push), Err(KiraError::Cancelled)));
        assert_eq!(g.peek().running, 0);
    }

    #[test]
    fn a_queued_transfer_that_gets_the_lock_after_exit_began_is_cancelled() {
        let (g, _) = gate();
        let pull = g.register(Op::Pull).unwrap();
        let (rx, h) = exit_in_background(&g);
        while !g.peek().stopping {
            thread::yield_now();
        }
        let proceed = g.proceed();
        let quit_now = g.peek().quit_now;
        drop(pull);
        assert!(matches!(proceed, Err(KiraError::Cancelled)), "{proceed:?}");
        assert!(!quit_now, "⌘Q without a pending close is not quit-now");
        assert_eq!(rx.recv_timeout(LONG), Ok(0));
        h.join().unwrap();
    }

    #[test]
    fn quit_now_does_not_wait_for_a_transfer_still_on_the_network() {
        let (g, _) = gate();
        let push = g.register(Op::Push).unwrap();
        let t0 = Instant::now();
        assert_eq!(g.on_close_requested(t0), CloseDecision::Block);
        assert_eq!(g.on_close_requested(t0 + ms(600)), CloseDecision::Allow);
        let (rx, h) = exit_in_background(&g);
        let returned = rx.recv_timeout(LONG);
        drop(push);
        assert_eq!(
            returned,
            Ok(1),
            "Exit should return with the push still on the network"
        );
        h.join().unwrap();
    }

    #[test]
    fn quit_now_waits_for_a_transfer_writing_the_repo() {
        // 等待提示亮著時按 ⌘Q = 立刻結束：Exit 在主執行緒上等寫完（關視窗那條改由 Hide 處理，見下一條）
        let (g, _) = gate();
        let pull = g.register(Op::Pull).unwrap();
        let local = g.enter_local().unwrap();
        assert_eq!(g.on_close_requested(Instant::now()), CloseDecision::Block);
        let (rx, h) = exit_in_background(&g);
        let early = rx.recv_timeout(WAIT);
        drop(local);
        let after = rx.recv_timeout(LONG);
        drop(pull);
        assert!(
            early.is_err(),
            "Exit returned while the pull was writing the repo: {early:?}"
        );
        assert_eq!(
            after,
            Ok(1),
            "once the writing ends, Exit returns without waiting for the network"
        );
        h.join().unwrap();
    }

    #[test]
    fn a_second_close_while_writing_hides_the_window_and_exits_once_the_writing_ends() {
        // 放行的話 Exit 會在主執行緒上等寫完，視窗要等事件迴圈結束才收：沒有反應的視窗掛在畫面上直到寫完
        // （實機測過）。改成不放行、藏起視窗，寫完的那一刻結束
        let (g, log) = gate();
        let pull = g.register(Op::Pull).unwrap();
        let local = g.enter_local().unwrap();
        let t0 = Instant::now();
        assert_eq!(g.on_close_requested(t0), CloseDecision::Block);
        assert_eq!(g.on_close_requested(t0 + ms(600)), CloseDecision::Hide);
        let p = g.peek();
        assert!(p.quit_now && p.stopping, "{p:?}");
        let exited_while_writing = exited(&log);
        drop(local);
        let exits = calls(&log).iter().filter(|c| *c == "exit").count();
        drop(pull);
        assert!(!exited_while_writing, "exited before the writing ended");
        assert_eq!(
            exits,
            1,
            "the end of the writing exits once: {:?}",
            calls(&log)
        );
    }

    #[test]
    fn a_hidden_quit_waits_for_every_write_to_end() {
        // 兩個 repo 的 pull 都在寫本機：最後一個寫完才結束
        let (g, log) = gate();
        let a = g.register(Op::Pull).unwrap();
        let b = g.register(Op::Pull).unwrap();
        let local_a = g.enter_local().unwrap();
        let local_b = g.enter_local().unwrap();
        let t0 = Instant::now();
        assert_eq!(g.on_close_requested(t0), CloseDecision::Block);
        assert_eq!(g.on_close_requested(t0 + ms(600)), CloseDecision::Hide);
        drop(local_a);
        let exited_after_first = exited(&log);
        drop(local_b);
        let exited_after_both = exited(&log);
        drop((a, b));
        assert!(!exited_after_first, "exited with a pull still writing");
        assert!(exited_after_both, "did not exit after the last write ended");
    }

    #[test]
    fn a_close_after_hiding_hides_again_until_the_writing_ends() {
        // 藏起之後又來的關閉（連按、hide 生效前就排著的事件）放行的話，Exit 在主執行緒上等寫完、
        // 視窗凍在畫面上，正是藏起來要避免的
        let (g, log) = gate();
        let pull = g.register(Op::Pull).unwrap();
        let local = g.enter_local().unwrap();
        let t0 = Instant::now();
        assert_eq!(g.on_close_requested(t0), CloseDecision::Block);
        assert_eq!(g.on_close_requested(t0 + ms(600)), CloseDecision::Hide);
        let before = calls(&log);
        let soon = g.on_close_requested(t0 + ms(650));
        let later = g.on_close_requested(t0 + ms(1600));
        let quiet = calls(&log) == before;
        drop(local);
        let after_writing = g.on_close_requested(t0 + ms(1700));
        drop(pull);
        assert_eq!(soon, CloseDecision::Hide, "a press right after hiding");
        assert_eq!(later, CloseDecision::Hide, "a press while still writing");
        assert!(quiet, "pressing again does more: {:?}", calls(&log));
        assert_eq!(
            after_writing,
            CloseDecision::Allow,
            "once the writing ended there is nothing to hide for"
        );
    }

    #[test]
    fn a_close_once_stopping_without_hiding_is_allowed() {
        // ⌘Q 等寫完的期間：視窗沒藏，關閉照常放行（Exit 本來就在等）
        let (g, _) = gate();
        let pull = g.register(Op::Pull).unwrap();
        let local = g.enter_local().unwrap();
        let (rx, h) = exit_in_background(&g);
        while !g.peek().stopping {
            thread::yield_now();
        }
        let during_exit = g.on_close_requested(Instant::now());
        drop(local);
        drop(pull);
        assert_eq!(rx.recv_timeout(LONG), Ok(0));
        h.join().unwrap();
        assert_eq!(during_exit, CloseDecision::Allow, "⌘Q while writing");

        // 立刻結束、沒在寫：放行過一次，再按也放行
        let (g, _) = gate();
        let push = g.register(Op::Push).unwrap();
        let t0 = Instant::now();
        assert_eq!(g.on_close_requested(t0), CloseDecision::Block);
        assert_eq!(g.on_close_requested(t0 + ms(600)), CloseDecision::Allow);
        let again = g.on_close_requested(t0 + ms(650));
        drop(push);
        assert_eq!(again, CloseDecision::Allow, "quit-now with nothing writing");

        // 自動關確認之後
        let (g, _) = gate();
        let mut push = g.register(Op::Push).unwrap();
        assert_eq!(g.on_close_requested(Instant::now()), CloseDecision::Block);
        push.succeed();
        drop(push);
        g.close_now(1);
        assert!(g.peek().stopping, "the auto close did not stop");
        assert_eq!(
            g.on_close_requested(Instant::now()),
            CloseDecision::Allow,
            "after the auto close"
        );
    }

    #[test]
    fn writing_that_ends_without_a_hidden_quit_does_not_exit() {
        // 沒按立刻結束：寫完就只是寫完
        let (g, log) = gate();
        let pull = g.register(Op::Pull).unwrap();
        let local = g.enter_local().unwrap();
        assert_eq!(g.on_close_requested(Instant::now()), CloseDecision::Block);
        drop(local);
        drop(pull);
        assert!(!exited(&log), "{:?}", calls(&log));
    }

    #[test]
    fn the_local_section_is_refused_only_for_quit_now() {
        // 立刻結束：不准進寫本機段（pull 不 checkout、push 不寫設定）
        let (g, _) = gate();
        let pull = g.register(Op::Pull).unwrap();
        let t0 = Instant::now();
        assert_eq!(g.on_close_requested(t0), CloseDecision::Block);
        assert_eq!(g.on_close_requested(t0 + ms(600)), CloseDecision::Allow);
        let refused = matches!(g.enter_local(), Err(KiraError::Cancelled));
        drop(pull);
        assert!(refused, "quit-now must not start writing the repo");

        // 只是決定結束（⌘Q）：照寫，Exit 等它寫完
        let (g, _) = gate();
        let pull = g.register(Op::Pull).unwrap();
        let (rx, h) = exit_in_background(&g);
        while !g.peek().stopping {
            thread::yield_now();
        }
        let local = g.enter_local();
        let allowed = local.is_ok();
        drop(local);
        drop(pull);
        assert!(allowed, "⌘Q must let a fetched pull finish writing");
        assert_eq!(rx.recv_timeout(LONG), Ok(0));
        h.join().unwrap();
    }

    #[test]
    fn closing_allows_with_nothing_running_blocks_once_then_quits_now() {
        let (g, log) = gate();
        assert_eq!(g.on_close_requested(Instant::now()), CloseDecision::Allow);
        assert!(
            g.peek().stopping,
            "allowing the last window's close decides to stop"
        );
        assert!(calls(&log).is_empty());

        let (g, log) = gate();
        let push = g.register(Op::Push).unwrap();
        let t0 = Instant::now();
        assert_eq!(g.on_close_requested(t0), CloseDecision::Block);
        assert_eq!(calls(&log), ["pending:1", "raise"]);
        assert_eq!(g.peek().close_pending, Some(1));
        assert_eq!(g.on_close_requested(t0 + ms(600)), CloseDecision::Allow);
        let p = g.peek();
        drop(push);
        assert!(p.quit_now && p.stopping, "{p:?}");
        assert_eq!(
            p.close_pending, None,
            "the second press clears the pending close"
        );
    }

    #[test]
    fn auto_close_asks_the_frontend_and_only_its_round_confirms() {
        // 成功結束 → close-ready、不直接結束；同一輪確認 → exit 一次並決定結束
        let (g, log) = gate();
        let mut push = g.register(Op::Push).unwrap();
        assert_eq!(g.on_close_requested(Instant::now()), CloseDecision::Block);
        push.succeed();
        drop(push);
        assert_eq!(calls(&log), ["pending:1", "raise", "ready:1"]);
        g.close_now(1);
        g.close_now(1);
        assert_eq!(calls(&log).iter().filter(|c| *c == "exit").count(), 1);
        assert!(g.peek().stopping);

        // 失敗 → close-cancelled，不送 close-ready
        let (g, log) = gate();
        let push = g.register(Op::Push).unwrap();
        assert_eq!(g.on_close_requested(Instant::now()), CloseDecision::Block);
        drop(push);
        assert_eq!(calls(&log), ["pending:1", "raise", "cancelled:push"]);

        // 同一輪取消之後 → 都沒有
        let (g, log) = gate();
        let mut push = g.register(Op::Push).unwrap();
        assert_eq!(g.on_close_requested(Instant::now()), CloseDecision::Block);
        g.cancel_close(1);
        push.succeed();
        drop(push);
        assert_eq!(calls(&log), ["pending:1", "raise"]);

        // 上一輪的取消晚到 → 新一輪照常 close-ready
        let (g, log) = gate();
        let mut push = g.register(Op::Push).unwrap();
        let t0 = Instant::now();
        assert_eq!(g.on_close_requested(t0), CloseDecision::Block);
        g.cancel_close(1);
        assert_eq!(g.on_close_requested(t0 + ms(600)), CloseDecision::Block);
        g.cancel_close(1);
        push.succeed();
        drop(push);
        assert_eq!(
            calls(&log),
            ["pending:1", "raise", "pending:2", "raise", "ready:2"]
        );
    }

    #[test]
    fn with_two_transfers_the_window_closes_after_the_second() {
        let (g, log) = gate();
        let mut a = g.register(Op::Push).unwrap();
        let mut b = g.register(Op::Pull).unwrap();
        assert_eq!(g.on_close_requested(Instant::now()), CloseDecision::Block);
        a.succeed();
        drop(a);
        assert_eq!(
            calls(&log),
            ["pending:1", "raise"],
            "one transfer still runs"
        );
        b.succeed();
        drop(b);
        assert_eq!(calls(&log), ["pending:1", "raise", "ready:1"]);
    }

    #[test]
    fn once_stopping_an_ending_transfer_does_not_ask_to_close() {
        // push 完、clone 還在跑時再按關閉：沒傳輸了 → 放行並決定結束（待關留著）；clone 結束時不再請前端確認
        let (g, log) = gate();
        let mut clone = g.admit_clone().unwrap();
        let mut push = g.register(Op::Push).unwrap();
        let t0 = Instant::now();
        assert_eq!(g.on_close_requested(t0), CloseDecision::Block);
        push.succeed();
        drop(push);
        assert_eq!(g.on_close_requested(t0 + ms(600)), CloseDecision::Allow);
        assert!(g.peek().stopping);
        clone.set_outcome(Outcome::Succeeded);
        drop(clone);
        assert_eq!(calls(&log), ["pending:1", "raise"]);
    }

    #[test]
    fn registering_after_the_window_closes_or_auto_close_is_confirmed_is_cancelled() {
        // 放行最後一個視窗的關閉：同一段鎖裡就決定結束
        let (g, _) = gate();
        assert_eq!(g.on_close_requested(Instant::now()), CloseDecision::Allow);
        assert!(matches!(g.register(Op::Push), Err(KiraError::Cancelled)));
        // 確認自動關：同樣在鎖裡決定結束
        let (g, _) = gate();
        let mut push = g.register(Op::Push).unwrap();
        assert_eq!(g.on_close_requested(Instant::now()), CloseDecision::Block);
        push.succeed();
        drop(push);
        g.close_now(1);
        assert!(matches!(g.register(Op::Pull), Err(KiraError::Cancelled)));
        assert!(matches!(g.admit_clone(), Err(KiraError::Cancelled)));
    }

    #[test]
    fn exit_with_a_pending_close_waits_only_for_writing() {
        let (g, _) = gate();
        let push = g.register(Op::Push).unwrap();
        assert_eq!(g.on_close_requested(Instant::now()), CloseDecision::Block);
        let (rx, h) = exit_in_background(&g);
        let returned = rx.recv_timeout(LONG);
        let p = g.peek();
        drop(push);
        assert_eq!(returned, Ok(1), "a pending close turns ⌘Q into quit-now");
        assert!(p.quit_now && p.close_pending.is_none(), "{p:?}");
        h.join().unwrap();
    }

    #[test]
    fn auto_close_waits_for_a_running_clone_in_either_order() {
        // push 先成功、clone 還在跑 → 不送；clone 成功才送
        let (g, log) = gate();
        let mut clone = g.admit_clone().unwrap();
        let mut push = g.register(Op::Push).unwrap();
        assert_eq!(g.on_close_requested(Instant::now()), CloseDecision::Block);
        push.succeed();
        drop(push);
        assert_eq!(calls(&log), ["pending:1", "raise"], "a clone still runs");
        clone.set_outcome(Outcome::Succeeded);
        drop(clone);
        assert_eq!(calls(&log), ["pending:1", "raise", "ready:1"]);

        // clone 先成功、push 後成功 → push 結束才送
        let (g, log) = gate();
        let mut clone = g.admit_clone().unwrap();
        let mut push = g.register(Op::Push).unwrap();
        assert_eq!(g.on_close_requested(Instant::now()), CloseDecision::Block);
        clone.set_outcome(Outcome::Succeeded);
        drop(clone);
        assert_eq!(calls(&log), ["pending:1", "raise"]);
        push.succeed();
        drop(push);
        assert_eq!(calls(&log), ["pending:1", "raise", "ready:1"]);
    }

    #[test]
    fn clone_admission_refuses_once_stopping_and_calls_a_pending_close_off() {
        let (g, _) = gate();
        assert_eq!(g.on_close_requested(Instant::now()), CloseDecision::Allow);
        assert!(matches!(g.admit_clone(), Err(KiraError::Cancelled)));
        assert_eq!(g.peek().clones, 0);

        let (g, _) = gate();
        let push = g.register(Op::Push).unwrap();
        assert_eq!(g.on_close_requested(Instant::now()), CloseDecision::Block);
        let clone = g.admit_clone().unwrap();
        let pending = g.peek().close_pending;
        drop(clone);
        drop(push);
        assert_eq!(pending, None, "starting a clone is going on with work");

        // 准入與確認自動關交錯：不是「准入、待關清掉、沒結束」就是「已決定結束、准入失敗」
        for admit_first in [true, false] {
            let (g, log) = gate();
            let mut push = g.register(Op::Push).unwrap();
            assert_eq!(g.on_close_requested(Instant::now()), CloseDecision::Block);
            push.succeed();
            drop(push);
            let admitted = if admit_first {
                let clone = g.admit_clone();
                g.close_now(1);
                clone.is_ok()
            } else {
                g.close_now(1);
                g.admit_clone().is_ok()
            };
            assert!(
                admitted != exited(&log),
                "admit_first={admit_first}: admitted={admitted}"
            );
        }
        // 兩個執行緒真的搶：同樣只會是其中一種
        for _ in 0..200 {
            let (g, log) = gate();
            let mut push = g.register(Op::Push).unwrap();
            assert_eq!(g.on_close_requested(Instant::now()), CloseDecision::Block);
            push.succeed();
            drop(push);
            let other = Arc::clone(&g);
            let h = thread::spawn(move || other.admit_clone().is_ok());
            g.close_now(1);
            let admitted = h.join().unwrap();
            assert!(admitted != exited(&log), "admitted={admitted}");
        }
    }

    #[test]
    fn close_now_does_nothing_unless_its_round_is_pending_and_everything_ended() {
        // 序號不同
        let (g, log) = gate();
        let mut push = g.register(Op::Push).unwrap();
        assert_eq!(g.on_close_requested(Instant::now()), CloseDecision::Block);
        push.succeed();
        drop(push);
        g.close_now(2);
        assert!(!exited(&log), "another round's confirmation");
        assert_eq!(g.peek().close_pending, Some(1));

        // 還有傳輸在跑
        let (g, log) = gate();
        let mut a = g.register(Op::Push).unwrap();
        let b = g.register(Op::Pull).unwrap();
        assert_eq!(g.on_close_requested(Instant::now()), CloseDecision::Block);
        a.succeed();
        drop(a);
        g.close_now(1);
        let while_running = exited(&log);
        drop(b);
        assert!(!while_running, "a transfer still runs");

        // 還有 clone 在跑
        let (g, log) = gate();
        let clone = g.admit_clone().unwrap();
        let mut push = g.register(Op::Push).unwrap();
        assert_eq!(g.on_close_requested(Instant::now()), CloseDecision::Block);
        push.succeed();
        drop(push);
        g.close_now(1);
        let while_cloning = exited(&log);
        drop(clone);
        assert!(!while_cloning, "a clone still runs");

        // 已決定結束（放行過關閉，待關還留著）
        let (g, log) = gate();
        let mut clone = g.admit_clone().unwrap();
        let mut push = g.register(Op::Push).unwrap();
        let t0 = Instant::now();
        assert_eq!(g.on_close_requested(t0), CloseDecision::Block);
        push.succeed();
        drop(push);
        assert_eq!(g.on_close_requested(t0 + ms(600)), CloseDecision::Allow);
        clone.set_outcome(Outcome::Succeeded);
        drop(clone);
        g.close_now(1);
        assert!(!exited(&log), "already stopping: {:?}", calls(&log));
    }

    #[test]
    fn a_failure_in_one_round_then_success_in_the_next_only_asks_to_close() {
        let (g, log) = gate();
        let a = g.register(Op::Push).unwrap();
        let mut b = g.register(Op::Pull).unwrap();
        let t0 = Instant::now();
        assert_eq!(g.on_close_requested(t0), CloseDecision::Block);
        drop(a);
        assert_eq!(g.on_close_requested(t0 + ms(600)), CloseDecision::Block);
        b.succeed();
        drop(b);
        assert_eq!(
            calls(&log),
            [
                "pending:1",
                "raise",
                "cancelled:push",
                "pending:2",
                "raise",
                "ready:2"
            ],
            "the frontend confirms; the gate never exits by itself"
        );
    }

    #[test]
    fn the_first_blocked_close_sends_the_notice_before_raising_the_window() {
        let (g, log) = gate();
        let push = g.register(Op::Push).unwrap();
        assert_eq!(g.on_close_requested(Instant::now()), CloseDecision::Block);
        let order = calls(&log);
        drop(push);
        assert_eq!(order, ["pending:1", "raise"]);
    }

    #[test]
    fn a_second_press_within_the_debounce_counts_as_the_same_press() {
        let (g, log) = gate();
        let mut push = g.register(Op::Push).unwrap();
        let t0 = Instant::now();
        assert_eq!(g.on_close_requested(t0), CloseDecision::Block);
        assert_eq!(g.on_close_requested(t0 + ms(499)), CloseDecision::Block);
        let p = g.peek();
        assert_eq!(p.close_pending, Some(1), "the same round");
        assert!(!p.quit_now && !p.stopping, "{p:?}");
        assert_eq!(
            calls(&log),
            ["pending:1", "raise"],
            "no second notice, no second raise"
        );
        push.succeed();
        drop(push);
        assert_eq!(calls(&log), ["pending:1", "raise", "ready:1"]);
    }

    #[test]
    fn a_press_exactly_at_the_debounce_quits_now() {
        let (g, _) = gate();
        let push = g.register(Op::Push).unwrap();
        let t0 = Instant::now();
        assert_eq!(g.on_close_requested(t0), CloseDecision::Block);
        let decision = g.on_close_requested(t0 + CLOSE_DEBOUNCE);
        let p = g.peek();
        drop(push);
        assert_eq!(decision, CloseDecision::Allow);
        assert!(
            p.quit_now && p.stopping && p.close_pending.is_none(),
            "{p:?}"
        );
    }

    #[test]
    fn a_triple_click_is_one_press_and_a_pause_then_quits() {
        let (g, _) = gate();
        let push = g.register(Op::Push).unwrap();
        let t0 = Instant::now();
        let presses: Vec<_> = [0, 300, 600, 1100]
            .iter()
            .map(|&n| g.on_close_requested(t0 + ms(n)))
            .collect();
        drop(push);
        assert_eq!(
            presses,
            [
                CloseDecision::Block,
                CloseDecision::Block,
                CloseDecision::Block,
                CloseDecision::Allow
            ],
            "each press is measured from the one before; 500ms after the third, the press quits"
        );
    }

    #[test]
    fn a_transfer_failing_between_two_presses_does_not_turn_the_second_into_a_quit() {
        // 只有一個傳輸：擋下 → 失敗（待關清掉）→ 200ms 後再按 → 照樣擋下、沒決定結束
        let (g, log) = gate();
        let push = g.register(Op::Push).unwrap();
        let t0 = Instant::now();
        assert_eq!(g.on_close_requested(t0), CloseDecision::Block);
        drop(push);
        assert_eq!(calls(&log), ["pending:1", "raise", "cancelled:push"]);
        assert_eq!(g.on_close_requested(t0 + ms(200)), CloseDecision::Block);
        assert!(!g.peek().stopping, "the failure line would go unseen");

        // 另一個還在跑：同樣的後一下擋下、不開新的一輪
        let (g, log) = gate();
        let a = g.register(Op::Push).unwrap();
        let b = g.register(Op::Pull).unwrap();
        let t0 = Instant::now();
        assert_eq!(g.on_close_requested(t0), CloseDecision::Block);
        drop(a);
        let second = g.on_close_requested(t0 + ms(200));
        let p = g.peek();
        drop(b);
        assert_eq!(second, CloseDecision::Block);
        assert_eq!(
            p.close_pending, None,
            "no new round: its notice would cover the failure line"
        );
        assert_eq!(
            calls(&log)
                .iter()
                .filter(|c| c.starts_with("pending:"))
                .count(),
            1
        );
    }

    #[test]
    fn cmd_q_right_after_a_blocked_close_quits_now() {
        // 防手震只管關閉鈕與 ⌘W：擋下之後馬上按 ⌘Q 一樣立刻結束（Exit 不收時刻；真實時間上離擋下不到 500ms）
        let (g, _) = gate();
        let push = g.register(Op::Push).unwrap();
        assert_eq!(g.on_close_requested(Instant::now()), CloseDecision::Block);
        let (rx, h) = exit_in_background(&g);
        let returned = rx.recv_timeout(LONG);
        let p = g.peek();
        drop(push);
        assert_eq!(returned, Ok(1));
        assert!(p.quit_now && p.close_pending.is_none(), "{p:?}");
        h.join().unwrap();
    }

    #[test]
    fn a_clone_guard_dropped_early_gives_its_count_back() {
        let (g, log) = gate();
        // try_reserve_dest 失敗之類的提早 return
        drop(g.admit_clone().unwrap());
        assert_eq!(g.peek().clones, 0);
        let mut push = g.register(Op::Push).unwrap();
        assert_eq!(g.on_close_requested(Instant::now()), CloseDecision::Block);
        push.succeed();
        drop(push);
        assert_eq!(calls(&log), ["pending:1", "raise", "ready:1"]);
    }

    #[test]
    fn a_clone_that_fails_calls_the_close_off_in_either_order() {
        // push 先成功、clone 後失敗
        let (g, log) = gate();
        let clone = g.admit_clone().unwrap();
        let mut push = g.register(Op::Push).unwrap();
        assert_eq!(g.on_close_requested(Instant::now()), CloseDecision::Block);
        push.succeed();
        drop(push);
        drop(clone);
        assert_eq!(calls(&log), ["pending:1", "raise", "cancelled:clone"]);

        // clone 先失敗、push 後成功
        let (g, log) = gate();
        let clone = g.admit_clone().unwrap();
        let mut push = g.register(Op::Push).unwrap();
        assert_eq!(g.on_close_requested(Instant::now()), CloseDecision::Block);
        drop(clone);
        push.succeed();
        drop(push);
        assert_eq!(calls(&log), ["pending:1", "raise", "cancelled:clone"]);
    }

    #[test]
    fn a_clone_the_user_cancelled_does_not_call_the_close_off() {
        let (g, log) = gate();
        let mut clone = g.admit_clone().unwrap();
        let mut push = g.register(Op::Push).unwrap();
        assert_eq!(g.on_close_requested(Instant::now()), CloseDecision::Block);
        clone.set_outcome(Outcome::Cancelled);
        drop(clone);
        assert_eq!(g.peek().close_pending, Some(1));
        push.succeed();
        drop(push);
        assert_eq!(calls(&log), ["pending:1", "raise", "ready:1"]);
    }

    #[test]
    fn a_new_gate_has_no_debounce_to_eat_the_first_press() {
        let g = Arc::new(TransportGate::new());
        assert_eq!(
            g.on_close_requested(Instant::now()),
            CloseDecision::Allow,
            "nothing runs: close"
        );

        let (g, log) = gate();
        let push = g.register(Op::Push).unwrap();
        assert_eq!(g.on_close_requested(Instant::now()), CloseDecision::Block);
        let order = calls(&log);
        drop(push);
        assert_eq!(
            order,
            ["pending:1", "raise"],
            "a new round, not a swallowed press"
        );
    }
}
