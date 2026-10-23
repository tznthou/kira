import { useRepoStore } from "@/stores/repoStore";

/** close-pending 收到之後這麼久之內，傳輸剛結束時前端自己送的 sync 讀取延後 */
export const CLOSE_READ_DELAY_MS = 600;

/**
 * 傳輸剛結束時前端自己送的讀取（成功後的重載、略過的背景 refresh 的補刷、clone 成功開 repo）延到 close-pending
 * 之後 600ms 再送，以收到的時刻算。後端的防手震只看兩次關閉之間隔多久：這些 sync 讀取在主執行緒上跑的時候，連點兩下
 * 關閉的後一下要等它們跑完才輪到，量到的間隔超過 500ms，同一次雙擊就變成「再按一次 = 立刻結束」
 */
export function afterCloseReadDelay(read: () => void): void {
  const at = useRepoStore.getState().closePendingAt;
  const wait = at === null ? 0 : at + CLOSE_READ_DELAY_MS - Date.now();
  if (wait <= 0) read();
  else setTimeout(read, wait);
}
