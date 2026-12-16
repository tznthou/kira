import { useEffect } from "react";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { closingNotice, useNoticeStore } from "@/stores/noticeStore";
import { useRepoStore } from "@/stores/repoStore";
import {
  cancelPendingClose,
  confirmClose,
  transportErrorNotice,
  type CloseCancelledEvent,
  type CloseRoundEvent,
} from "@/lib/tauri";

// 只印錯誤碼：IPC 的錯誤物件不進 console.error（git2 的訊息可能帶路徑）
const logCode = (cmd: string) => (err: unknown) => {
  const code =
    typeof err === "object" && err !== null && "code" in err ? String((err as { code: unknown }).code) : "UNKNOWN";
  console.error(`[kira] ${cmd} failed: code=${code}`);
};

function onClosePending(closeId: number) {
  const { pushPull, repoId, transfersInFlight, cloneInFlight } = useRepoStore.getState();
  useRepoStore.setState({ closePendingAt: Date.now() });
  // 只有一個傳輸、就是這個 repo 的那次、也沒有 clone 在跑，才說是哪一種：換過 repo、還有別的在跑時，前端不知道等的是
  // 哪一次；自動關也等 clone，只說「after the push」的話，push 結束了視窗卻沒關，使用者以為卡住、再按一次就切斷 clone
  const op =
    transfersInFlight === 1 && !cloneInFlight && pushPull.op !== null && pushPull.repoId === repoId
      ? pushPull.op
      : null;
  useNoticeStore.getState().show(closingNotice(op, closeId));
}

function onCloseReady(closeId: number) {
  const notice = useNoticeStore.getState().notice;
  // 站牌還是那一輪的等待提示才確認：換成失敗句之後才收到的不理（那次失敗要讓使用者看到）
  if (notice?.tone === "wait" && notice.closeId === closeId) confirmClose(closeId).catch(logCode("app_close_now"));
}

function onCloseCancelled(op: CloseCancelledEvent["op"]) {
  const notice = useNoticeStore.getState().notice;
  // 等待提示亮著（不管哪一輪）才換：那次失敗使用者還沒看過。不在時不動
  if (notice?.tone !== "wait") return;
  // clone 的錯誤畫在 Clone 對話框裡（以失敗結束時它一定開著）：只撤下等待提示
  if (op === "clone") {
    useNoticeStore.getState().clear();
    return;
  }
  // 通用句：那次稍後自己 settle 時換成具體那句（換過 repo 的也會，句子不說是哪個 repo）。具體句先到的話，這裡看到
  // 站牌已經不是等待提示、不動：兩種到達順序最後都是具體那句
  useNoticeStore.getState().show({ ...transportErrorNotice(op === "pull" ? "Pull" : "Push", null), from: op });
}

/** 關視窗時有傳輸在跑：後端的三個事件。掛在 App root、只掛一次——跟著 repoId 重掛的話，重掛的空檔會漏掉 close-pending */
export function useCloseEvents(): void {
  useEffect(() => {
    let cancelled = false;
    const unlisteners: UnlistenFn[] = [];
    const subscribe = <T>(name: string, handler: (payload: T) => void) => {
      listen<T>(name, (event) => handler(event.payload))
        .then((fn) => {
          if (cancelled) fn();
          else unlisteners.push(fn);
        })
        .catch((err) => console.error(`[kira] failed to listen ${name}:`, err));
    };
    subscribe<CloseRoundEvent>("transport:close-pending", (p) => onClosePending(p.close_id));
    subscribe<CloseRoundEvent>("transport:close-ready", (p) => onCloseReady(p.close_id));
    subscribe<CloseCancelledEvent>("transport:close-cancelled", (p) => onCloseCancelled(p.op));
    // 等待提示變成「不是等待提示」（Keep open、被清、被失敗句蓋過去）→ 取消那一輪；換成新一輪的等待提示不送
    const unsubscribe = useNoticeStore.subscribe((state, prev) => {
      const was = prev.notice;
      if (was?.tone === "wait" && was.closeId !== null && state.notice?.tone !== "wait") {
        cancelPendingClose(was.closeId).catch(logCode("app_cancel_close"));
      }
    });
    return () => {
      cancelled = true;
      unlisteners.forEach((fn) => fn());
      unsubscribe();
    };
  }, []);
}
