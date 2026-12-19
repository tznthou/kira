// 全窗對話框（Clone、分支的對話框）的鍵盤處理共用的部分：Tab 焦點陷阱與 Esc。
// 關視窗時有傳輸在跑，站牌的等待提示浮在對話框的遮罩上：它的 Keep open 在對話框外、DOM 順序在前

/** 對話框裡 Tab 走得到的元素。tabindex=-1 的不算（遮罩上那顆 Dismiss 用它） */
export function getFocusables(container: HTMLElement): HTMLElement[] {
  const sel = "button:not([disabled]),input:not([disabled]),select:not([disabled]),textarea:not([disabled]),[href],[tabindex]";
  return Array.from(container.querySelectorAll<HTMLElement>(sel)).filter((el) => el.tabIndex !== -1);
}

/**
 * 焦點在站牌提示裡：這時的 Esc 是給提示的，對話框不理——Clone 的關閉 = 取消 clone，待關照樣留著、push 跑完照樣
 * 自動關，跟使用者的意思相反。只看這一種：點過卡片裡不能取得焦點的地方、或按過按鈕（macOS 的 WebKit 不給按鈕焦點），
 * 焦點都在 body，「焦點不在對話框裡就不理」會讓 Esc 在一般使用下失效
 */
export function escBelongsToNotice(): boolean {
  return document.activeElement?.closest("#notice") != null;
}

/**
 * Tab / Shift+Tab 留在對話框裡；等待提示亮著時 Keep open 也在循環裡。焦點跑出循環（點過背景）就拉回第一個；兩端繞圈；
 * Keep open 跟對話框之間那一步也自己移——原生的 Tab 會從 Keep open 走到它後面的工具列，Shift+Tab 從對話框第一個
 * 走回 .app 裡
 */
export function trapTab(e: KeyboardEvent, dialog: HTMLElement): void {
  const inside = getFocusables(dialog);
  const keepOpen = document.getElementById("notice-keep");
  const stops = keepOpen ? [keepOpen, ...inside] : inside;
  if (stops.length === 0) return;
  const i = stops.indexOf(document.activeElement as HTMLElement);
  const last = stops.length - 1;
  let next: HTMLElement | null = null;
  if (i === -1) next = stops[0];
  else if (e.shiftKey && i === 0) next = stops[last];
  else if (!e.shiftKey && i === last) next = stops[0];
  else if (keepOpen && (i === 0 || (e.shiftKey && i === 1))) next = stops[e.shiftKey ? i - 1 : i + 1];
  if (next) {
    e.preventDefault();
    next.focus();
  }
}
