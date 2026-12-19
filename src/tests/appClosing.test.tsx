import { describe, it, expect, vi, beforeEach, afterEach } from "vitest";
import { render, fireEvent, waitFor, cleanup, act, within } from "@testing-library/react";
import App from "@/App";
import { useRepoStore } from "@/stores/repoStore";
import { useGraphStore } from "@/stores/graphStore";
import { useNoticeStore } from "@/stores/noticeStore";
import { useAuthStore } from "@/stores/authStore";

// 關視窗時有傳輸在跑：後端擋下第一次關閉、送 close-pending，站牌換成等待提示；傳輸都成功就送 close-ready，
// 前端確認才結束；失敗送 close-cancelled。等待提示不見了（Keep open、使用者發起的操作、失敗句蓋過去…）→
// 取消那一輪。有傳輸在跑（不分 repo）時略過 focus / watcher 的背景 refresh，全部結束時補一次；
// close-pending 之後 600ms 內，傳輸剛結束時前端自己送的讀取延後（防手震被主執行緒拖慢）
const h = vi.hoisted(() => ({
  handlers: new Map<string, (e: { payload: unknown }) => void>(),
  listened: [] as string[],
}));

vi.mock("@/lib/tauri", async () => {
  const actual = await vi.importActual<typeof import("@/lib/tauri")>("@/lib/tauri");
  return {
    ...actual,
    getRepoInfo: vi.fn(),
    getAheadBehind: vi.fn(),
    getStatus: vi.fn(),
    getGraph: vi.fn(),
    listBranches: vi.fn(),
    getBranchStats: vi.fn(),
    githubGetAuthStatus: vi.fn(),
    getRecentRepos: vi.fn(),
    openRecentRepo: vi.fn(),
    pushBranch: vi.fn(),
    pullBranch: vi.fn(),
    pickCloneDest: vi.fn(),
    cloneStart: vi.fn(),
    cloneCancel: vi.fn(),
    cancelPendingClose: vi.fn(),
    confirmClose: vi.fn(),
  };
});

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn((name: string, handler: (e: { payload: unknown }) => void) => {
    h.listened.push(name);
    h.handlers.set(name, handler);
    return Promise.resolve(() => undefined);
  }),
}));

// 漏出去的延後讀取：close-pending 之後傳輸結束，收尾的讀取延到 close-pending 後 600ms。用真計時器排下、測試結束時還沒
// 跑的話，它落在後面的測試裡呼叫 IPC（App 卸載了、閉包還在；下一條的 beforeEach 把 store 設回同一個 repo），只在全套
// 並行時偶爾紅。每條測試結束時查這個數要是 0：close-pending 之後讓傳輸結束，只在假計時器底下做（假計時器排的在
// useRealTimers 時丟掉、不會觸發），其他的傳輸留著不結束
const delayed = vi.hoisted(() => ({ pending: 0 }));
vi.mock("@/lib/closeReadDelay", async () => {
  const actual = await vi.importActual<typeof import("@/lib/closeReadDelay")>("@/lib/closeReadDelay");
  return {
    ...actual,
    afterCloseReadDelay: (read: () => void) => {
      if (vi.isFakeTimers()) return actual.afterCloseReadDelay(read);
      delayed.pending++;
      actual.afterCloseReadDelay(() => {
        delayed.pending--;
        read();
      });
    },
  };
});

import {
  getRepoInfo,
  getAheadBehind,
  getStatus,
  getGraph,
  listBranches,
  getBranchStats,
  githubGetAuthStatus,
  getRecentRepos,
  openRecentRepo,
  pushBranch,
  pullBranch,
  pickCloneDest,
  cloneStart,
  cloneCancel,
  cancelPendingClose,
  confirmClose,
  type GraphData,
  type AheadBehindInfo,
  type RepoInfo,
  type PushResult,
  type ListBranchesResult,
} from "@/lib/tauri";

const mocked = {
  getRepoInfo: vi.mocked(getRepoInfo),
  getAheadBehind: vi.mocked(getAheadBehind),
  getStatus: vi.mocked(getStatus),
  getGraph: vi.mocked(getGraph),
  listBranches: vi.mocked(listBranches),
  getBranchStats: vi.mocked(getBranchStats),
  githubGetAuthStatus: vi.mocked(githubGetAuthStatus),
  getRecentRepos: vi.mocked(getRecentRepos),
  openRecentRepo: vi.mocked(openRecentRepo),
  pushBranch: vi.mocked(pushBranch),
  pullBranch: vi.mocked(pullBranch),
  pickCloneDest: vi.mocked(pickCloneDest),
  cloneStart: vi.mocked(cloneStart),
  cloneCancel: vi.mocked(cloneCancel),
  cancelPendingClose: vi.mocked(cancelPendingClose),
  confirmClose: vi.mocked(confirmClose),
};

const REPO = "AAAAAAAAAAAAAAAAAAAAA";
const OTHER = "BBBBBBBBBBBBBBBBBBBBB";
const INFO: RepoInfo = { path: "/tmp/repo", head_branch: "main", branches: [], remotes: ["origin"] };
const OTHER_INFO: RepoInfo = { path: "/tmp/other", head_branch: "main", branches: [], remotes: ["origin"] };
const SYNCED: AheadBehindInfo = {
  ahead: 1,
  behind: 0,
  has_upstream: true,
  tracking_ref_exists: true,
  upstream_remote: "origin",
  upstream_branch: "main",
};
const EMPTY_GRAPH: GraphData = {
  commits: [],
  branches: [],
  tags: [],
  truncated: false,
  head: { oid: null, branch: null },
  default_branch: null,
};
const LOCAL_MAIN = { name: "main", is_current: true, is_remote: false, upstream: null };

function openRepoInStore() {
  useRepoStore.setState({
    repoId: REPO,
    repoInfo: INFO,
    workingTreeStatus: { staged: [], unstaged: [], conflicted: [], unstaged_truncated: false },
    loading: false,
    commitLoading: false,
    refreshing: false,
    refreshSource: null,
    pushPull: { op: null, repoId: null, percent: null, opId: 0 },
    aheadBehind: SYNCED,
    aheadBehindRequestId: 0,
    branches: [],
    branchStats: {},
    transfersInFlight: 0,
    transfersSince: null,
    refreshOwed: false,
    closePendingAt: null,
    cloneInFlight: false,
  });
  useGraphStore.getState().actions.setRepoId(REPO);
  useGraphStore.getState().actions.setGraphData(EMPTY_GRAPH);
}

function deferred<T>() {
  let resolve!: (v: T) => void;
  let reject!: (e: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

async function emit(name: string, payload: unknown) {
  const handler = h.handlers.get(name);
  expect(handler, `nothing listens to ${name}`).toBeDefined();
  await act(async () => handler!({ payload }));
}

const transfers = () => useRepoStore.getState().transfersInFlight;
const setTransfers = (n: number) => act(() => useRepoStore.setState({ transfersInFlight: n }));
const notice = () => useNoticeStore.getState().notice;
const topbarText = (c: HTMLElement) => c.querySelector(".topbar #notice-text")?.textContent ?? null;
const hasNotice = (c: HTMLElement) => c.querySelector(".topbar")?.classList.contains("has-notice") ?? false;
const sidebarClone = (c: HTMLElement) =>
  Array.from(c.querySelectorAll<HTMLButtonElement>(".sidebar button")).find((b) => b.textContent === "Clone")!;
// Clone 對話框裡的那顆 Clone（側欄也有一顆同名的）
const dialogClone = () => within(document.querySelector<HTMLElement>('[role="dialog"]')!).getByText("Clone");

async function renderApp() {
  const utils = render(<App />);
  await waitFor(() => expect(h.handlers.has("repo:external-change")).toBe(true));
  return utils;
}

async function startPush(c: HTMLElement) {
  const push = deferred<PushResult>();
  mocked.pushBranch.mockReturnValue(push.promise);
  fireEvent.click(c.querySelector("#push")!);
  await waitFor(() => expect(mocked.pushBranch).toHaveBeenCalled());
  return push;
}

// 從側欄開 Clone 對話框、跑到 clone 進行中（出現 Cancel clone）
async function startAClone(utils: Awaited<ReturnType<typeof renderApp>>) {
  fireEvent.click(sidebarClone(utils.container));
  fireEvent.change(utils.getByPlaceholderText("https://github.com/owner/repo.git"), {
    target: { value: "https://github.com/octocat/Hello-World.git" },
  });
  fireEvent.click(utils.getByText("Choose folder..."));
  await waitFor(() => expect(utils.getByText("/tmp/dest")).toBeTruthy());
  await act(async () => fireEvent.click(dialogClone()));
  await waitFor(() => expect(utils.getByText("Cancel clone")).toBeTruthy());
}

describe("App: closing the window while a transfer runs", () => {
  beforeEach(() => {
    delayed.pending = 0;
    h.handlers.clear();
    h.listened.length = 0;
    Object.values(mocked).forEach((m) => m.mockReset());
    mocked.githubGetAuthStatus.mockResolvedValue({ authenticated: false, username: null });
    mocked.getRecentRepos.mockResolvedValue([{ path: "/tmp/other", last_opened: 0 }]);
    mocked.getStatus.mockResolvedValue({ staged: [], unstaged: [], conflicted: [], unstaged_truncated: false });
    mocked.getGraph.mockResolvedValue(EMPTY_GRAPH);
    mocked.getAheadBehind.mockResolvedValue(SYNCED);
    mocked.getRepoInfo.mockResolvedValue(INFO);
    mocked.listBranches.mockResolvedValue({ branches: [], detached_head_oid: null });
    mocked.getBranchStats.mockResolvedValue({});
    mocked.cancelPendingClose.mockResolvedValue(undefined);
    mocked.confirmClose.mockResolvedValue(undefined);
    mocked.pickCloneDest.mockResolvedValue({ dest: "/tmp/dest" });
    mocked.cloneStart.mockResolvedValue({ clone_id: "c9" });
    mocked.cloneCancel.mockResolvedValue({ cancelled: true });
    useNoticeStore.setState({ notice: null });
    useAuthStore.getState().reset();
    openRepoInStore();
    vi.spyOn(console, "error").mockImplementation(() => {});
    vi.spyOn(console, "info").mockImplementation(() => {});
  });

  afterEach(() => {
    const leaked = delayed.pending;
    cleanup();
    vi.useRealTimers();
    vi.restoreAllMocks();
    expect(leaked, "a delayed read is pending on a real timer: it fires in a later test").toBe(0);
  });

  // ---------- the waiting notice ----------

  it("test_closing_pendingDuringAPushHere_showsTheWaitingNoticeNamingThePush", async () => {
    const { container } = await renderApp();
    await startPush(container);
    await emit("transport:close-pending", { close_id: 7 });

    const el = container.querySelector("#notice")!;
    expect(el.classList.contains("wait")).toBe(true);
    expect(el.getAttribute("role")).toBe("status");
    expect(topbarText(container)).toBe("Closing after the push.");
    expect(el.getAttribute("title")).toBe("Closing after the push. Close the window again to quit now.");
    expect(el.querySelector(".notice-mark use")?.getAttribute("href")).toBe("#i-wait");
    expect(container.querySelector("#notice-keep")?.textContent).toBe("Keep open");
    expect(container.querySelector("#notice-x")).toBeNull();
    expect(notice()?.closeId).toBe(7);
  });

  it("test_closing_pendingWithTheTransferElsewhereOrSeveral_saysTheGenericSentence", async () => {
    const { container } = await renderApp();
    // 傳輸在別的 repo：這個 repo 的工具列閒著，前端不知道等的是哪一次
    setTransfers(1);
    await emit("transport:close-pending", { close_id: 2 });
    expect(topbarText(container)).toBe("Closing after the transfer.");
    // 這個 repo 在推、另一個也在跑
    setTransfers(0);
    await startPush(container);
    setTransfers(2);
    await emit("transport:close-pending", { close_id: 3 });
    expect(topbarText(container)).toBe("Closing after the transfer.");
  });

  it("test_closing_pendingWhileACloneRuns_saysTheGenericSentence", async () => {
    // 自動關也等 clone：只說「after the push」的話，push 結束了視窗卻沒關，使用者以為卡住、再按一次就把 clone 切斷
    const utils = await renderApp();
    await startPush(utils.container);
    await startAClone(utils);
    await emit("transport:close-pending", { close_id: 30 });
    expect(topbarText(utils.container)).toBe("Closing after the transfer.");
  });

  it("test_closing_pendingWhileACloneIsBeingCancelled_saysTheGenericSentence", async () => {
    // 取消要等 libgit2 下一次回呼才停（DNS / TLS 階段可能好幾秒），自動關照樣等它
    const utils = await renderApp();
    await startPush(utils.container);
    await startAClone(utils);
    fireEvent.click(utils.getByText("Cancel clone"));
    await waitFor(() => expect(utils.getByText("Cancelling...")).toBeTruthy());
    await emit("transport:close-pending", { close_id: 37 });
    expect(topbarText(utils.container)).toBe("Closing after the transfer.");
  });

  it("test_closing_pendingAfterSwitchingAwayFromThePushingRepo_saysTheGenericSentence", async () => {
    // 換過 repo：工具列只畫這個 repo 的，看不到那次 push；只剩它一個在跑也不說是哪一種
    const { container } = await renderApp();
    await startPush(container);
    mocked.openRecentRepo.mockResolvedValue({ repo_id: OTHER, info: OTHER_INFO });
    fireEvent.click(container.querySelector('.repo-item[title="/tmp/other"]')!);
    await waitFor(() => expect(useRepoStore.getState().repoId).toBe(OTHER));
    expect(transfers()).toBe(1);
    await emit("transport:close-pending", { close_id: 38 });
    expect(topbarText(container)).toBe("Closing after the transfer.");
  });

  it("test_closing_keepOpen_cancelsThatRound", async () => {
    const { container } = await renderApp();
    setTransfers(1);
    await emit("transport:close-pending", { close_id: 5 });
    fireEvent.click(container.querySelector("#notice-keep")!);
    expect(hasNotice(container)).toBe(false);
    expect(mocked.cancelPendingClose).toHaveBeenCalledWith(5);
  });

  it("test_closing_keepOpenAboveTheCloneDialog_handsTheFocusBackToTheDialog", async () => {
    // 按鈕跟著提示不見：焦點交回對話框本身，不掉到 body
    const { container } = await renderApp();
    fireEvent.click(sidebarClone(container));
    setTransfers(1);
    await emit("transport:close-pending", { close_id: 36 });
    const keep = container.querySelector<HTMLButtonElement>("#notice-keep")!;
    keep.focus();
    fireEvent.click(keep);
    expect(hasNotice(container)).toBe(false);
    expect(document.activeElement).toBe(document.querySelector('[role="dialog"]'));
  });

  it("test_closing_keepOpenDuringAClone_leavesTheFocusOnTheDialog_notOnCancelClone", async () => {
    // clone 進行中，對話框裡第一個能按的是 Cancel clone：焦點給它的話，按了 Keep open 要 clone 跑完的人，
    // 再按一下 Enter 就把 clone 取消了
    const utils = await renderApp();
    await startAClone(utils);
    setTransfers(1);
    await emit("transport:close-pending", { close_id: 39 });
    const keep = utils.container.querySelector<HTMLButtonElement>("#notice-keep")!;
    keep.focus();
    fireEvent.click(keep);
    expect(document.activeElement).toBe(document.querySelector('[role="dialog"]'));
    expect(document.activeElement).not.toBe(utils.getByText("Cancel clone"));
  });

  it("test_closing_aFailureLineReplacingIt_cancelsThatRound", async () => {
    const { container } = await renderApp();
    const push = await startPush(container);
    // 失敗收尾的補讀也延後 600ms：在假計時器底下讓它失敗、推過 600ms（見檔頭的延後讀取守衛）
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "Date"] });
    await emit("transport:close-pending", { close_id: 3 });
    await act(async () => push.reject({ code: "NETWORK_ERROR" }));
    expect(topbarText(container)).toBe("Push failed. Network error.");
    expect(mocked.cancelPendingClose).toHaveBeenCalledWith(3);
    await act(async () => void (await vi.advanceTimersByTimeAsync(600)));
  });

  it("test_closing_startingAPush_cancelsThatRound", async () => {
    const { container } = await renderApp();
    setTransfers(1);
    await emit("transport:close-pending", { close_id: 4 });
    // 留著不結束（成功收尾的重載會延後，見檔頭的延後讀取守衛）
    mocked.pushBranch.mockReturnValue(deferred<PushResult>().promise);
    fireEvent.click(container.querySelector("#push")!);
    expect(mocked.cancelPendingClose).toHaveBeenCalledWith(4);
    await waitFor(() => expect(mocked.pushBranch).toHaveBeenCalled());
  });

  it("test_closing_aNewRoundReplacingIt_doesNotCancel", async () => {
    await renderApp();
    setTransfers(1);
    await emit("transport:close-pending", { close_id: 1 });
    await emit("transport:close-pending", { close_id: 2 });
    expect(notice()?.closeId).toBe(2);
    expect(mocked.cancelPendingClose).not.toHaveBeenCalled();
  });

  it("test_closing_cancelledWhileWaiting_saysTheOpsGenericFailure_evenForAnOlderRound", async () => {
    const { container } = await renderApp();
    setTransfers(1);
    await emit("transport:close-pending", { close_id: 5 });
    await emit("transport:close-cancelled", { op: "push" });
    expect(topbarText(container)).toBe("Push failed.");
    expect(notice()?.tone).not.toBe("wait");
    expect(mocked.cancelPendingClose).toHaveBeenCalledWith(5);
    // 上一輪的失敗晚到、新一輪已經在等：照樣換成失敗句，取消帶新一輪的序號
    await emit("transport:close-pending", { close_id: 7 });
    await emit("transport:close-cancelled", { op: "pull" });
    expect(topbarText(container)).toBe("Pull failed.");
    expect(mocked.cancelPendingClose).toHaveBeenLastCalledWith(7);
  });

  it("test_closing_cancelledWithoutTheWaitingNotice_changesNothing", async () => {
    const { container } = await renderApp();
    await emit("transport:close-cancelled", { op: "push" });
    expect(hasNotice(container)).toBe(false);
    act(() => useNoticeStore.getState().show({ title: "Refresh failed." }));
    await emit("transport:close-cancelled", { op: "push" });
    expect(topbarText(container)).toBe("Refresh failed.");
  });

  it("test_closing_cloneCancelled_onlyTakesTheWaitingNoticeDown", async () => {
    const { container } = await renderApp();
    setTransfers(1);
    await emit("transport:close-pending", { close_id: 10 });
    await emit("transport:close-cancelled", { op: "clone" });
    expect(hasNotice(container)).toBe(false);
  });

  it("test_closing_ready_confirmsOnlyWhileItsRoundIsWaiting", async () => {
    await renderApp();
    setTransfers(1);
    await emit("transport:close-pending", { close_id: 6 });
    await emit("transport:close-ready", { close_id: 6 });
    expect(mocked.confirmClose).toHaveBeenCalledWith(6);
    // 換成失敗句之後才收到
    await emit("transport:close-pending", { close_id: 8 });
    await emit("transport:close-cancelled", { op: "push" });
    await emit("transport:close-ready", { close_id: 8 });
    expect(mocked.confirmClose).not.toHaveBeenCalledWith(8);
    // 別輪的
    await emit("transport:close-pending", { close_id: 9 });
    await emit("transport:close-ready", { close_id: 7 });
    expect(mocked.confirmClose).not.toHaveBeenCalledWith(7);
  });

  it("test_closing_eventListenersAreMountedOnce_notPerRepo", async () => {
    const { container } = await renderApp();
    await waitFor(() => expect(h.handlers.has("transport:close-pending")).toBe(true));
    mocked.openRecentRepo.mockResolvedValue({ repo_id: OTHER, info: OTHER_INFO });
    fireEvent.click(container.querySelector('.repo-item[title="/tmp/other"]')!);
    await waitFor(() => expect(useRepoStore.getState().repoId).toBe(OTHER));
    for (const name of ["transport:close-pending", "transport:close-ready", "transport:close-cancelled"]) {
      expect(h.listened.filter((n) => n === name)).toHaveLength(1);
    }
  });

  it("test_closing_ipcRejections_logOnlyTheErrorCode", async () => {
    const { container } = await renderApp();
    const error = vi.mocked(console.error);
    mocked.cancelPendingClose.mockRejectedValue({ code: "IPC_X", message: "/Users/someone/secret" });
    mocked.confirmClose.mockRejectedValue({ code: "IPC_Y", message: "/Users/someone/secret" });
    setTransfers(1);
    await emit("transport:close-pending", { close_id: 15 });
    fireEvent.click(container.querySelector("#notice-keep")!);
    await waitFor(() => expect(error.mock.calls.flat().join(" ")).toContain("code=IPC_X"));
    await emit("transport:close-pending", { close_id: 16 });
    await emit("transport:close-ready", { close_id: 16 });
    await waitFor(() => expect(error.mock.calls.flat().join(" ")).toContain("code=IPC_Y"));
    expect(error.mock.calls.flat().some((a) => typeof a === "object")).toBe(false);
    expect(error.mock.calls.flat().join(" ")).not.toContain("secret");
  });

  // ---------- dialogs and other users' actions ----------

  it("test_closing_openingCloneOrABranchDialog_takesTheWaitingNoticeDown", async () => {
    const { container } = await renderApp();
    setTransfers(1);
    await emit("transport:close-pending", { close_id: 11 });
    fireEvent.click(sidebarClone(container));
    expect(hasNotice(container)).toBe(false);
    expect(mocked.cancelPendingClose).toHaveBeenCalledWith(11);
    fireEvent.keyDown(window, { key: "Escape" });
    await waitFor(() => expect(document.querySelector('[aria-label="Clone repository"]')).toBeNull());

    await emit("transport:close-pending", { close_id: 12 });
    fireEvent.click(container.querySelector("#create-branch")!);
    expect(hasNotice(container)).toBe(false);
    expect(mocked.cancelPendingClose).toHaveBeenCalledWith(12);
  });

  it("test_closing_startingAClone_takesTheWaitingNoticeDown", async () => {
    const { container, getByPlaceholderText, getByText } = await renderApp();
    fireEvent.click(sidebarClone(container));
    setTransfers(1);
    await emit("transport:close-pending", { close_id: 13 });
    expect(hasNotice(container)).toBe(true);
    fireEvent.change(getByPlaceholderText("https://github.com/owner/repo.git"), {
      target: { value: "https://github.com/octocat/Hello-World.git" },
    });
    fireEvent.click(getByText("Choose folder..."));
    await waitFor(() => expect(getByText("/tmp/dest")).toBeTruthy());
    await act(async () => fireEvent.click(dialogClone()));
    expect(hasNotice(container)).toBe(false);
    expect(mocked.cancelPendingClose).toHaveBeenCalledWith(13);
  });

  it("test_closing_aCloneOpeningItsRepo_keepsTheWaitingNotice_butTheUserOpeningOneCancels", async () => {
    const utils = await renderApp();
    const { container } = utils;
    await startAClone(utils);

    setTransfers(1);
    await emit("transport:close-pending", { close_id: 14 });
    // 跳過 600ms 的延後：這條不量它
    act(() => useRepoStore.setState({ closePendingAt: Date.now() - 1000 }));
    mocked.getRepoInfo.mockResolvedValue(OTHER_INFO);
    await emit("clone:done", { clone_id: "c9", kind: "Ok", data: { path: "/tmp/other", repo_id: OTHER } });
    await waitFor(() => expect(useRepoStore.getState().repoId).toBe(OTHER));
    expect(notice()?.closeId).toBe(14);
    expect(mocked.cancelPendingClose).not.toHaveBeenCalled();

    // 使用者自己開 repo：照舊清掉、取消
    mocked.openRecentRepo.mockResolvedValue({ repo_id: REPO, info: INFO });
    fireEvent.click(container.querySelector('.repo-item[title="/tmp/other"]')!);
    await waitFor(() => expect(mocked.cancelPendingClose).toHaveBeenCalledWith(14));
  });

  // ---------- transfers in flight: background refresh waits ----------

  it("test_transfers_aWatcherEventWhileOneRuns_readsOnlyTheRepoInfo", async () => {
    await renderApp();
    setTransfers(1);
    [mocked.getGraph, mocked.getStatus, mocked.getRepoInfo].forEach((m) => m.mockClear());
    await emit("repo:external-change", { repo_id: REPO });
    await waitFor(() => expect(mocked.getRepoInfo).toHaveBeenCalledWith(REPO));
    expect(mocked.getGraph).not.toHaveBeenCalled();
    expect(mocked.getStatus).not.toHaveBeenCalled();
  });

  it("test_transfers_focusWhileOneRuns_doesNotReadTheStatus", async () => {
    await renderApp();
    setTransfers(1);
    mocked.getStatus.mockClear();
    act(() => void window.dispatchEvent(new Event("focus")));
    await act(async () => {});
    expect(mocked.getStatus).not.toHaveBeenCalled();
  });

  it("test_transfers_whenTheLastEnds_aSkippedRefreshRunsOnce_andItsFailureIsSilent", async () => {
    const { container } = await renderApp();
    const push = await startPush(container);
    await emit("repo:external-change", { repo_id: REPO });
    mocked.getStatus.mockClear();
    mocked.getGraph.mockRejectedValue({ code: "GIT_ERROR" });
    await act(async () => push.reject({ code: "NETWORK_ERROR" }));
    await waitFor(() => expect(mocked.getStatus).toHaveBeenCalledTimes(1));
    await act(async () => {});
    expect(topbarText(container)).toBe("Push failed. Network error.");
  });

  it("test_transfers_theSkippedRefreshWhenATransferElsewhereEnds_failsSilentlyToo", async () => {
    // 上一條的補刷併進了這個 repo 的收尾；傳輸在別的 repo 時沒有收尾可併，補刷自己跑，失敗一樣不提示（站牌可能是
    // 那次傳輸的失敗句，例如等待關閉時收到的 close-cancelled）
    const { container } = await renderApp();
    setTransfers(1);
    await emit("repo:external-change", { repo_id: REPO });
    act(() => useNoticeStore.getState().show({ title: "Push failed.", from: "push" }));
    mocked.getStatus.mockClear();
    mocked.getGraph.mockRejectedValue({ code: "GIT_ERROR" });
    setTransfers(0);
    await waitFor(() => expect(mocked.getStatus).toHaveBeenCalledTimes(1));
    await waitFor(() => expect(useRepoStore.getState().refreshing).toBe(false));
    expect(topbarText(container)).toBe("Push failed.");
  });

  it("test_transfers_whenTheLastEnds_withNothingSkipped_noRefreshRuns", async () => {
    // 傳輸在別的 repo：這個 repo 沒有收尾補讀，多送的 refresh 才看得出來
    await renderApp();
    setTransfers(1);
    mocked.getStatus.mockClear();
    setTransfers(0);
    await act(async () => {});
    expect(mocked.getStatus).not.toHaveBeenCalled();
  });

  it("test_transfers_aSkippedRefreshAndTheRereadAfterThePushHere_goOutAsOneSeries", async () => {
    // 同一個 repo：收尾補讀讀的就是補刷要讀的（repo 資訊在略過 watcher 事件時讀過），不另外送一串——同樣的 sync 讀取
    // 在主執行緒上跑兩次，連點兩下關閉的後一下要多等一倍
    const { container } = await renderApp();
    const push = await startPush(container);
    await emit("repo:external-change", { repo_id: REPO });
    const ipc = [mocked.getGraph, mocked.getAheadBehind, mocked.getStatus, mocked.listBranches, mocked.getRepoInfo];
    ipc.forEach((m) => m.mockClear());
    await act(async () => push.resolve({ success: true, upstream_set: null }));
    await waitFor(() => expect(transfers()).toBe(0));
    await waitFor(() => expect(mocked.listBranches).toHaveBeenCalled());
    await act(async () => {});
    for (const m of ipc) expect(m).toHaveBeenCalledTimes(1);
  });

  it("test_transfers_aSkippedRefreshGoesIntoTheRereadHere_evenWithAnotherTransferRunning", async () => {
    // 這裡的 push 結束時別的 repo 還在傳：之前略過的由收尾讀到，全部結束時不再補；收尾之後才略過的才補
    const { container } = await renderApp();
    const push = await startPush(container);
    act(() => useRepoStore.setState((s) => ({ transfersInFlight: s.transfersInFlight + 1 })));
    await emit("repo:external-change", { repo_id: REPO });
    mocked.listBranches.mockClear();
    await act(async () => push.resolve({ success: true, upstream_set: null }));
    await waitFor(() => expect(mocked.listBranches).toHaveBeenCalled());
    expect(transfers()).toBe(1);
    mocked.getStatus.mockClear();
    setTransfers(0);
    await act(async () => {});
    expect(mocked.getStatus).not.toHaveBeenCalled();

    setTransfers(1);
    await emit("repo:external-change", { repo_id: REPO });
    setTransfers(0);
    await waitFor(() => expect(mocked.getStatus).toHaveBeenCalledTimes(1));
  });

  it("test_transfers_aBackgroundRefreshRunningWhenOneStarts_skipsTheBranchStatsUntilTheEnd", async () => {
    await renderApp();
    mocked.listBranches.mockResolvedValue({ branches: [LOCAL_MAIN], detached_head_oid: null });
    const graph = deferred<GraphData>();
    const branches = deferred<ListBranchesResult>();
    mocked.getGraph.mockReturnValueOnce(graph.promise);
    mocked.listBranches.mockReturnValueOnce(branches.promise);
    await emit("repo:external-change", { repo_id: REPO });
    // refresh 跑到一半，傳輸開始了（例：另一個 repo 的 push）；分支清單在那之後才回來
    setTransfers(1);
    await act(async () => {
      branches.resolve({ branches: [LOCAL_MAIN], detached_head_oid: null });
      graph.resolve(EMPTY_GRAPH);
    });
    await waitFor(() => expect(useRepoStore.getState().refreshing).toBe(false));
    await act(async () => {});
    // App 的那次與分支清單自己的補讀都不送
    expect(mocked.getBranchStats).not.toHaveBeenCalled();
    // 全部結束：補一次，這次讀 stats
    setTransfers(0);
    await waitFor(() => expect(mocked.getBranchStats).toHaveBeenCalled());
  });

  it("test_transfers_whenTheLastEndsDuringARefresh_theSkippedRefreshWaitsForItThenRunsOnce", async () => {
    const { container } = await renderApp();
    // 另一個 repo 在傳輸：這個 repo 的 watcher 事件略過、欠一次；使用者按的 Refresh 照送，讀 graph 卡住
    setTransfers(1);
    await emit("repo:external-change", { repo_id: REPO });
    const graph = deferred<GraphData>();
    mocked.getGraph.mockReturnValueOnce(graph.promise);
    fireEvent.click(container.querySelector("#refresh")!);
    await waitFor(() => expect(useRepoStore.getState().refreshing).toBe(true));
    mocked.getStatus.mockClear();
    // 傳輸結束時 refresh 還在跑：不疊上去
    setTransfers(0);
    await act(async () => {});
    expect(mocked.getStatus).not.toHaveBeenCalled();
    // refresh 結束：補那一次
    await act(async () => graph.resolve(EMPTY_GRAPH));
    await waitFor(() => expect(mocked.getStatus).toHaveBeenCalledTimes(1));
    await act(async () => {});
    expect(mocked.getStatus).toHaveBeenCalledTimes(1);
  });

  it("test_transfers_aUserRefreshWhileOneRuns_readsTheBranchStats_andOwesNothing", async () => {
    // 只略過背景的 refresh：使用者按的照讀 stats，傳輸結束時也不多補一次
    const { container } = await renderApp();
    mocked.listBranches.mockResolvedValue({ branches: [LOCAL_MAIN], detached_head_oid: null });
    setTransfers(1);
    fireEvent.click(container.querySelector("#refresh")!);
    await waitFor(() => expect(mocked.getBranchStats).toHaveBeenCalled());
    await waitFor(() => expect(useRepoStore.getState().refreshing).toBe(false));
    mocked.getStatus.mockClear();
    setTransfers(0);
    await act(async () => {});
    expect(mocked.getStatus).not.toHaveBeenCalled();
  });

  it("test_transfers_theBranchListChangingOutsideARefreshWhileOneRuns_readsTheNewBranchStats", async () => {
    // 例：傳輸期間建了分支（使用者的操作），分支清單換新，缺的 stats 照讀
    await renderApp();
    setTransfers(1);
    mocked.getBranchStats.mockClear();
    act(() => useRepoStore.setState({ branches: [LOCAL_MAIN] }));
    await waitFor(() => expect(mocked.getBranchStats).toHaveBeenCalled());
  });

  it("test_transfers_runOpGivesItsCountBack_onSuccessFailureAndRepoSwitch", async () => {
    const { container } = await renderApp();
    const info = vi.mocked(console.info);

    let push = await startPush(container);
    expect(transfers()).toBe(1);
    expect(info.mock.calls.flat().join(" ")).toContain("transfers in flight: background refresh paused");
    await act(async () => push.resolve({ success: true, upstream_set: null }));
    await waitFor(() => expect(transfers()).toBe(0));
    expect(info.mock.calls.flat().join(" ")).toMatch(/transfers in flight: none, after \d+ms/);

    mocked.pushBranch.mockReset();
    push = await startPush(container);
    await act(async () => push.reject({ code: "NETWORK_ERROR" }));
    await waitFor(() => expect(transfers()).toBe(0));

    mocked.pushBranch.mockReset();
    push = await startPush(container);
    mocked.openRecentRepo.mockResolvedValue({ repo_id: OTHER, info: OTHER_INFO });
    fireEvent.click(container.querySelector('.repo-item[title="/tmp/other"]')!);
    await waitFor(() => expect(useRepoStore.getState().repoId).toBe(OTHER));
    expect(transfers()).toBe(1);
    // 換過 repo 也一樣：還在跑的那次照樣略過新 repo 的 watcher
    mocked.getGraph.mockClear();
    await emit("repo:external-change", { repo_id: OTHER });
    expect(mocked.getGraph).not.toHaveBeenCalled();
    await act(async () => push.resolve({ success: true, upstream_set: null }));
    await waitFor(() => expect(transfers()).toBe(0));
  });

  // ---------- reads right after a close-pending wait 600ms ----------

  it("test_closing_theReloadAfterASuccessfulPush_waits600msFromTheClosePending", async () => {
    const { container } = await renderApp();
    const push = await startPush(container);
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "Date"] });
    await emit("transport:close-pending", { close_id: 20 });
    mocked.getGraph.mockClear();
    await act(async () => push.resolve({ success: true, upstream_set: null }));
    expect(mocked.getGraph).not.toHaveBeenCalled();
    await act(async () => void (await vi.advanceTimersByTimeAsync(599)));
    expect(mocked.getGraph).not.toHaveBeenCalled();
    await act(async () => void (await vi.advanceTimersByTimeAsync(1)));
    expect(mocked.getGraph).toHaveBeenCalledWith(REPO);
  });

  it("test_closing_theRereadAfterAFailedPush_waits600msFromTheClosePending", async () => {
    const { container } = await renderApp();
    const push = await startPush(container);
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "Date"] });
    await emit("transport:close-pending", { close_id: 40 });
    [mocked.getGraph, mocked.getStatus].forEach((m) => m.mockClear());
    await act(async () => push.reject({ code: "NETWORK_ERROR" }));
    expect(mocked.getGraph).not.toHaveBeenCalled();
    expect(mocked.getStatus).not.toHaveBeenCalled();
    await act(async () => void (await vi.advanceTimersByTimeAsync(599)));
    expect(mocked.getGraph).not.toHaveBeenCalled();
    await act(async () => void (await vi.advanceTimersByTimeAsync(1)));
    expect(mocked.getGraph).toHaveBeenCalledWith(REPO);
    expect(mocked.getStatus).toHaveBeenCalledWith(REPO);
  });

  it("test_closing_theSkippedRefreshAtTheEnd_waits600msFromTheClosePending", async () => {
    const { container } = await renderApp();
    const push = await startPush(container);
    await emit("repo:external-change", { repo_id: REPO });
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "Date"] });
    await emit("transport:close-pending", { close_id: 21 });
    mocked.getStatus.mockClear();
    await act(async () => push.reject({ code: "NETWORK_ERROR" }));
    expect(mocked.getStatus).not.toHaveBeenCalled();
    await act(async () => void (await vi.advanceTimersByTimeAsync(599)));
    expect(mocked.getStatus).not.toHaveBeenCalled();
    await act(async () => void (await vi.advanceTimersByTimeAsync(1)));
    expect(mocked.getStatus).toHaveBeenCalled();
  });

  it("test_closing_aCloneOpeningItsRepoRightAfter_waits600msFromTheClosePending", async () => {
    const utils = await renderApp();
    await startAClone(utils);
    mocked.getRepoInfo.mockResolvedValue(OTHER_INFO);
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "Date"] });
    await emit("transport:close-pending", { close_id: 32 });
    mocked.getGraph.mockClear();
    await emit("clone:done", { clone_id: "c9", kind: "Ok", data: { path: "/tmp/other", repo_id: OTHER } });
    await act(async () => void (await vi.advanceTimersByTimeAsync(599)));
    expect(useRepoStore.getState().repoId).toBe(REPO);
    expect(mocked.getGraph).not.toHaveBeenCalled();
    await act(async () => void (await vi.advanceTimersByTimeAsync(1)));
    expect(mocked.getGraph).toHaveBeenCalledWith(OTHER);
  });

  it("test_closing_theDelayedRereadAfterAPush_isDroppedWhenTheRepoChangesMeanwhile", async () => {
    const { container } = await renderApp();
    const push = await startPush(container);
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "Date"] });
    await emit("transport:close-pending", { close_id: 42 });
    await act(async () => push.resolve({ success: true, upstream_set: null }));
    // 延後的那 600ms 裡換到別的 repo（開 repo 自己會讀）
    mocked.openRecentRepo.mockResolvedValue({ repo_id: OTHER, info: OTHER_INFO });
    fireEvent.click(container.querySelector('.repo-item[title="/tmp/other"]')!);
    await act(async () => void (await vi.advanceTimersByTimeAsync(0)));
    expect(useRepoStore.getState().repoId).toBe(OTHER);
    mocked.getGraph.mockClear();
    await act(async () => void (await vi.advanceTimersByTimeAsync(600)));
    expect(mocked.getGraph).not.toHaveBeenCalled();
  });

  it("test_closing_aTransferStartingWithinThe600ms_keepsTheSkippedRefreshOwed", async () => {
    await renderApp();
    setTransfers(1);
    await emit("repo:external-change", { repo_id: REPO });
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "Date"] });
    await emit("transport:close-pending", { close_id: 33 });
    mocked.getStatus.mockClear();
    setTransfers(0);
    await act(async () => void (await vi.advanceTimersByTimeAsync(300)));
    setTransfers(1);
    await act(async () => void (await vi.advanceTimersByTimeAsync(300)));
    expect(mocked.getStatus).not.toHaveBeenCalled();
    // 那次也結束：補（close-pending 已過 600ms，不再延後）
    setTransfers(0);
    await act(async () => {});
    expect(mocked.getStatus).toHaveBeenCalledTimes(1);
  });

  it("test_closing_aRefreshStartingWithinThe600ms_keepsTheSkippedRefreshOwedUntilItEnds", async () => {
    const { container } = await renderApp();
    setTransfers(1);
    await emit("repo:external-change", { repo_id: REPO });
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "Date"] });
    await emit("transport:close-pending", { close_id: 34 });
    setTransfers(0);
    const graph = deferred<GraphData>();
    mocked.getGraph.mockReturnValueOnce(graph.promise);
    fireEvent.click(container.querySelector("#refresh")!);
    mocked.getStatus.mockClear();
    await act(async () => void (await vi.advanceTimersByTimeAsync(600)));
    expect(mocked.getStatus).not.toHaveBeenCalled();
    await act(async () => graph.resolve(EMPTY_GRAPH));
    await act(async () => void (await vi.advanceTimersByTimeAsync(0)));
    expect(mocked.getStatus).toHaveBeenCalledTimes(1);
  });
});
