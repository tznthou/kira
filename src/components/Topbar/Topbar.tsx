import { useEffect, useLayoutEffect, useRef, type CSSProperties, type ReactNode } from "react";
import { useRepoStore } from "@/stores/repoStore";
import { CLOSING_HINT, useNoticeStore } from "@/stores/noticeStore";
import { useHomeDir } from "@/hooks/useHomeDir";
import type { HeadInfo } from "@/lib/tauri";
import { repoName, tildePath } from "@/lib/displayPath";
import { focusBack } from "@/lib/focusBack";
import type { RouteMap } from "@/lib/routeMap";

// v8 基準的站牌（.topbar）：品牌、站名與路徑、你在哪條線、失敗提示、工具列、你的線。
// DOM 與 class、id 照基準（v8.css 用 #push / #refresh / #theme 定寬與鏡像）；工具列內容由 App 組。
interface TopbarProps {
  /** 與 head 同一份 graphData 算出的路線；null = 載入中或算不出來 */
  routes: RouteMap | null;
  head: HeadInfo | null;
  children: ReactNode;
}

export function Topbar({ routes, head, children }: TopbarProps) {
  const hasNotice = useNoticeStore((s) => s.notice !== null);
  // Overlay 標題列下整條站牌就是標題列：deep = 子樹裡非互動的地方都能拖視窗、雙擊 zoom
  // （按鈕等互動元素不拖；帳號選單自己設 false）
  return (
    <header className={hasNotice ? "topbar has-notice" : "topbar"} data-tauri-drag-region="deep">
      <div className="brand">
        <svg className="flake" aria-hidden="true">
          <use href="#flake" />
        </svg>
        Kira
      </div>
      <span className="vr" aria-hidden="true" />
      <Station />
      <YouAre routes={routes} head={head} />
      <NoticeSign />
      <div className="tools">{children}</div>
      <YourLine />
    </header>
  );
}

// 你的線與沿線的小金箔：這個 repo 在 push 時，金箔照進度沿線前進（同基準：按下時量一次線長、決定要不要跑，
// 每個進度事件放一次位置，CSS 過渡把那一步抹平）；結束時淡出，240ms 後歸位——拿掉行內的位置、回到 CSS 的起點，
// DOM 跟沒推過一樣。有人要求減少動態就不跑
function YourLine() {
  const repoId = useRepoStore((s) => s.repoId);
  const pushPull = useRepoStore((s) => s.pushPull);
  const pushing = pushPull.op === "push" && pushPull.repoId === repoId;
  const percent = pushing ? (pushPull.percent ?? 0) : 0;
  const carriage = useRef<SVGSVGElement>(null);
  // 這一趟的線長；null = 沒在跑
  const span = useRef<number | null>(null);
  const home = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);

  useLayoutEffect(() => {
    const el = carriage.current;
    if (!pushing || !el || window.matchMedia("(prefers-reduced-motion: reduce)").matches) return;
    // 上一趟的歸位還沒到就又按：不讓它把這一趟拉回起點
    clearTimeout(home.current);
    span.current = (el.parentElement?.clientWidth ?? 0) - 18;
    el.classList.add("run");
    return () => {
      span.current = null;
      el.classList.remove("run");
      home.current = setTimeout(() => el.removeAttribute("style"), 240);
    };
  }, [pushing]);

  useLayoutEffect(() => {
    const el = carriage.current;
    if (el && span.current !== null) el.style.transform = `translateX(${((percent / 100) * span.current).toFixed(1)}px)`;
  }, [pushing, percent]);

  useEffect(() => () => clearTimeout(home.current), []);

  return (
    <div className="your-line" aria-hidden="true">
      <svg className="carriage" id="carriage" ref={carriage}>
        <use href="#flake" />
      </svg>
    </div>
  );
}

function Station() {
  const path = useRepoStore((s) => s.repoInfo?.path ?? null);
  const home = useHomeDir();
  if (path === null) return null;
  return (
    <div className="station">
      <span className="st-name">{repoName(path)}</span>
      <span className="st-path" title={path}>
        {home === undefined ? "" : tildePath(path, home)}
      </span>
    </div>
  );
}

// 「你在這裡」：路線算得出 HEAD 才畫。載入中（graphData 先清空）、讀不到 HEAD、detached 在視窗外、
// computeRoutes 丟錯 → 只留站名。unborn（HEAD 指向還沒有 commit 的分支）照樣寫分支，後面加
// 「No commits yet」。圓標顏色 = 強調色 = 你所在的線
function YouAre({ routes, head }: { routes: RouteMap | null; head: HeadInfo | null }) {
  if (!routes || !head || routes.head.letter === null) return null;
  const unborn = head.oid === null;
  if (unborn && head.branch === null) return null;
  const detached = head.branch === null;
  const short = head.oid?.slice(0, 7) ?? "";
  const line = { "--l": `var(--l-${routes.accent})` } as CSSProperties;
  const title = unborn
    ? `${head.branch} has no commits yet`
    : detached
      ? `HEAD is detached at ${short} — no branch is checked out`
      : "Current branch";
  return (
    <div className="youare" id="youare" title={title}>
      <span className="lbl" id="you-lbl">
        {detached ? "Detached at" : "You are on"}
      </span>
      <span className="rd lg" id="you-rd" style={line} aria-hidden="true">
        {routes.head.letter}
      </span>
      <span className={detached ? "bn mono" : "bn"} id="you-bn">
        {detached ? short : head.branch}
      </span>
      {unborn && (
        <span className="note" id="you-note">
          No commits yet
        </span>
      )}
    </div>
  );
}

// 失敗提示：佔站名與 youare 的位置（.has-notice），× 關掉後焦點回到出錯的元素（看不見就退回它的分頁）。
// 等待色調（關視窗時有傳輸在跑）：一則狀態不是警報，Keep open 取代 ×——× 看起來就是「關閉」，按它反而會取消關閉。
// key 跟著每次 show 換：同一句再出現也重播進場（.enter）
function NoticeSign() {
  const notice = useNoticeStore((s) => s.notice);
  const clear = useNoticeStore((s) => s.clear);
  const wait = notice?.tone === "wait";
  const dismiss = () => {
    const from = notice?.from;
    clear();
    focusBack(typeof from === "function" ? from() : from ? document.getElementById(from) : null);
  };
  // Keep open：取消等待中的關閉（訂閱 noticeStore 的那支送 app_cancel_close）。按鈕跟著提示不見：對話框開著時
  // 焦點交回對話框（focusBack 沒有元素時只做這件事）
  const keepOpen = () => {
    clear();
    focusBack(null);
  };
  const title = !notice
    ? undefined
    : wait
      ? `${notice.title} ${CLOSING_HINT}`
      : notice.detail
        ? `${notice.title} ${notice.detail}`
        : notice.title;
  return (
    <div
      className={wait ? "notice enter wait" : "notice enter"}
      id="notice"
      role={wait ? "status" : "alert"}
      key={notice?.seq ?? 0}
      title={title}
    >
      <svg className="notice-mark" aria-hidden="true">
        <use href={wait ? "#i-wait" : "#i-bad"} />
      </svg>
      <span className="notice-text" id="notice-text">
        {notice && (
          <>
            <b>{notice.title}</b>
            {notice.detail ? ` ${notice.detail}` : null}
          </>
        )}
      </span>
      {wait ? (
        <button className="notice-keep" id="notice-keep" type="button" onClick={keepOpen}>
          Keep open
        </button>
      ) : (
        <button className="notice-x" id="notice-x" type="button" aria-label="Dismiss" title="Dismiss" onClick={dismiss}>
          <svg aria-hidden="true">
            <use href="#i-x" />
          </svg>
        </button>
      )}
    </div>
  );
}
