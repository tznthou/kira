import { describe, it, expect, vi, beforeEach, afterEach } from "vitest";
import { render, fireEvent, waitFor, cleanup, act } from "@testing-library/react";
import App from "@/App";
import { useRepoStore } from "@/stores/repoStore";
import { useGraphStore } from "@/stores/graphStore";
import { useNoticeStore } from "@/stores/noticeStore";
import { useAuthStore } from "@/stores/authStore";

// push / pull 結束時的收尾：settle 只認自己那次（操作代號）。push 中換到別的 repo 再換回來、再按一次 Push——同一個
// 路徑拿回同一個 repoId——第一次的 settle 不能清掉第二次的忙碌，也不能替它收尾。成功與失敗都補讀 graph、ahead/behind、
// status、分支與 stats，repo 資訊只在成功後讀；成功後讀不到 graph 或 repo 資訊說「Graph reload failed.」，失敗後讀不到
// 什麼都不說（站牌留著傳輸自己的失敗句）
const h = vi.hoisted(() => ({ handlers: new Map<string, (e: { payload: unknown }) => void>() }));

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
    cancelPendingClose: vi.fn(),
    confirmClose: vi.fn(),
  };
});

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn((name: string, handler: (e: { payload: unknown }) => void) => {
    h.handlers.set(name, handler);
    return Promise.resolve(() => undefined);
  }),
}));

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
  cancelPendingClose,
  confirmClose,
  type GraphData,
  type AheadBehindInfo,
  type RepoInfo,
  type PushResult,
  type PullResult,
  type ListBranchesResult,
  type WorkingTreeStatus,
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
  cancelPendingClose: vi.mocked(cancelPendingClose),
  confirmClose: vi.mocked(confirmClose),
};

const REPO = "AAAAAAAAAAAAAAAAAAAAA";
const OTHER = "BBBBBBBBBBBBBBBBBBBBB";
const INFO: RepoInfo = { path: "/tmp/repo", head_branch: "main", branches: [], remotes: ["origin"] };
const OTHER_INFO: RepoInfo = { path: "/tmp/other", head_branch: "main", branches: [], remotes: ["origin"] };
const SYNCED: AheadBehindInfo = {
  ahead: 1,
  behind: 1,
  has_upstream: true,
  tracking_ref_exists: true,
  upstream_remote: "origin",
  upstream_branch: "main",
};
const CLEAN: WorkingTreeStatus = { staged: [], unstaged: [], conflicted: [], unstaged_truncated: false };
const EMPTY_GRAPH: GraphData = {
  commits: [],
  branches: [],
  tags: [],
  truncated: false,
  head: { oid: null, branch: null },
  default_branch: null,
};
const LOCAL_MAIN = { name: "main", is_current: true, is_remote: false, upstream: null };
// 收尾讀到的：每一份都跟開 repo 時的不同，才看得出寫進去了
const NEW_GRAPH: GraphData = { ...EMPTY_GRAPH, truncated: true };
const NEW_STATUS: WorkingTreeStatus = { ...CLEAN, unstaged: [{ path: "pulled.txt", status: "Modified" }] };
const NEW_INFO: RepoInfo = { ...INFO, remotes: ["origin", "fork"] };
const NEW_BRANCHES: ListBranchesResult = { branches: [LOCAL_MAIN], detached_head_oid: null };

function openRepoInStore() {
  useRepoStore.setState({
    repoId: REPO,
    repoInfo: INFO,
    workingTreeStatus: CLEAN,
    statusError: false,
    statusUserPendingId: null,
    loading: false,
    commitLoading: false,
    refreshing: false,
    refreshSource: null,
    pushPull: { op: null, repoId: null, percent: null, opId: 0 },
    aheadBehind: SYNCED,
    branches: [],
    branchesError: false,
    branchStats: {},
    transfersInFlight: 0,
    transfersSince: null,
    refreshOwed: false,
    closePendingAt: null,
    cloneInFlight: false,
    switchedAwayOps: [],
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

const reads = () => [
  mocked.getGraph,
  mocked.getAheadBehind,
  mocked.getStatus,
  mocked.listBranches,
  mocked.getRepoInfo,
  mocked.getBranchStats,
];
const transfers = () => useRepoStore.getState().transfersInFlight;
const topbarText = (c: HTMLElement) => c.querySelector(".topbar #notice-text")?.textContent ?? null;
const pushButton = (c: HTMLElement) => c.querySelector<HTMLButtonElement>("#push")!;
const switchedAway = () => useRepoStore.getState().switchedAwayOps;

async function emit(name: string, payload: unknown) {
  await act(async () => h.handlers.get(name)!({ payload }));
}

async function renderApp() {
  const utils = render(<App />);
  await waitFor(() => expect(h.handlers.has("repo:external-change")).toBe(true));
  return utils;
}

// 按 Push，push 留著不結束（測試決定它怎麼結束）
async function startPush(c: HTMLElement) {
  const push = deferred<PushResult>();
  const before = mocked.pushBranch.mock.calls.length;
  mocked.pushBranch.mockReturnValueOnce(push.promise);
  fireEvent.click(pushButton(c));
  await waitFor(() => expect(mocked.pushBranch).toHaveBeenCalledTimes(before + 1));
  return push;
}

async function startPull(c: HTMLElement) {
  const pull = deferred<PullResult>();
  mocked.pullBranch.mockReturnValueOnce(pull.promise);
  fireEvent.click(c.querySelector("#pull")!);
  await waitFor(() => expect(mocked.pullBranch).toHaveBeenCalled());
  return pull;
}

// 從側欄的近期清單開 repo，等它開完（開的期間清單停用）
async function openRecent(c: HTMLElement, path: string, id: string) {
  const item = () => c.querySelector<HTMLButtonElement>(`.repo-item[title="${path}"]`)!;
  await waitFor(() => expect(item().disabled).toBe(false));
  fireEvent.click(item());
  await waitFor(() => expect(useRepoStore.getState().repoId).toBe(id));
  await waitFor(() => expect(item().disabled).toBe(false));
}

// push 中換到別的 repo 再換回來，再按一次 Push：兩次都還沒結束
async function pushTwiceAcrossASwitch(c: HTMLElement) {
  const first = await startPush(c);
  await openRecent(c, "/tmp/other", OTHER);
  await openRecent(c, "/tmp/repo", REPO);
  await waitFor(() => expect(pushButton(c).disabled).toBe(false));
  const second = await startPush(c);
  expect(transfers()).toBe(2);
  return { first, second };
}

describe("App: settling a push or pull", () => {
  beforeEach(() => {
    h.handlers.clear();
    Object.values(mocked).forEach((m) => m.mockReset());
    mocked.githubGetAuthStatus.mockResolvedValue({ authenticated: false, username: null });
    mocked.getRecentRepos.mockResolvedValue([
      { path: "/tmp/repo", last_opened: 0 },
      { path: "/tmp/other", last_opened: 0 },
    ]);
    mocked.openRecentRepo.mockImplementation(async (path) =>
      path === "/tmp/other" ? { repo_id: OTHER, info: OTHER_INFO } : { repo_id: REPO, info: INFO },
    );
    mocked.getStatus.mockResolvedValue(CLEAN);
    mocked.getGraph.mockResolvedValue(EMPTY_GRAPH);
    mocked.getAheadBehind.mockResolvedValue(SYNCED);
    mocked.getRepoInfo.mockImplementation(async (id) => (id === OTHER ? OTHER_INFO : INFO));
    mocked.listBranches.mockResolvedValue({ branches: [], detached_head_oid: null });
    mocked.getBranchStats.mockResolvedValue({});
    mocked.cancelPendingClose.mockResolvedValue(undefined);
    mocked.confirmClose.mockResolvedValue(undefined);
    useNoticeStore.setState({ notice: null });
    useAuthStore.getState().reset();
    openRepoInStore();
    vi.spyOn(console, "error").mockImplementation(() => {});
    vi.spyOn(console, "info").mockImplementation(() => {});
    vi.spyOn(console, "warn").mockImplementation(() => {});
  });

  afterEach(() => {
    cleanup();
    vi.restoreAllMocks();
  });

  // ---------- only its own op settles ----------

  it("test_settle_theFirstPushFailingAfterASwitchAndBack_leavesTheSecondBusy_andSaysNothing", async () => {
    const { container } = await renderApp();
    const { first, second } = await pushTwiceAcrossASwitch(container);

    await act(async () => first.reject({ code: "REJECTED" }));
    await waitFor(() => expect(transfers()).toBe(1));
    // 第二次還在推：忙碌留著，第一次的失敗不上站牌
    expect(useRepoStore.getState().pushPull.op).toBe("push");
    expect(pushButton(container).disabled).toBe(true);
    expect(pushButton(container).title).toBe("Pushing to origin…");
    expect(useNoticeStore.getState().notice).toBeNull();
    expect(switchedAway()).toEqual([]);

    // 第二次自己的失敗才說
    await act(async () => second.reject({ code: "NETWORK_ERROR" }));
    await waitFor(() => expect(topbarText(container)).toBe("Push failed. Network error."));
    expect(useRepoStore.getState().pushPull.op).toBeNull();
  });

  it("test_settle_theFirstPushsLateSuccessAfterASwitchAndBack_rereadsNothing_andLeavesTheSecondBusy", async () => {
    const { container } = await renderApp();
    const { first, second } = await pushTwiceAcrossASwitch(container);
    reads().forEach((m) => m.mockClear());

    await act(async () => first.resolve({ success: true, upstream_set: null }));
    await waitFor(() => expect(transfers()).toBe(1));
    await act(async () => {});
    expect(mocked.getGraph).not.toHaveBeenCalled();
    expect(mocked.getStatus).not.toHaveBeenCalled();
    expect(useRepoStore.getState().pushPull.op).toBe("push");

    // 收尾的是第二次自己的結束
    await act(async () => second.resolve({ success: true, upstream_set: null }));
    await waitFor(() => expect(mocked.getGraph).toHaveBeenCalledWith(REPO));
    expect(useRepoStore.getState().pushPull.op).toBeNull();
  });

  // 換 repo 清掉的狀態連代號一起清：留著的話，舊 repo 的那次結束時會認成自己的，收尾讀到新 repo 上。失敗照樣要說
  // （殼層操作的失敗一律上站牌），但焦點不還給新 repo 的按鈕
  it("test_settle_aPushFailingAfterSwitchingAway_saysItsFailure_butLeavesTheOtherRepoAlone", async () => {
    const { container } = await renderApp();
    const push = await startPush(container);
    await openRecent(container, "/tmp/other", OTHER);
    reads().forEach((m) => m.mockClear());

    await act(async () => push.reject({ code: "REJECTED" }));
    await waitFor(() => expect(transfers()).toBe(0));
    await act(async () => {});
    expect(topbarText(container)).toBe("Push rejected. Pull first.");
    expect(useNoticeStore.getState().notice?.from).toBeNull();
    expect(mocked.getGraph).not.toHaveBeenCalled();
    expect(useRepoStore.getState().pushPull.op).toBeNull();
    expect(switchedAway()).toEqual([]);
  });

  it("test_settle_aPushFailingAfterSwitchingAwayAndBack_saysItsFailure", async () => {
    const { container } = await renderApp();
    const push = await startPush(container);
    await openRecent(container, "/tmp/other", OTHER);
    await openRecent(container, "/tmp/repo", REPO);

    await act(async () => push.reject({ code: "NETWORK_ERROR" }));
    await waitFor(() => expect(transfers()).toBe(0));
    await waitFor(() => expect(topbarText(container)).toBe("Push failed. Network error."));
    expect(useNoticeStore.getState().notice?.from).toBeNull();
    expect(switchedAway()).toEqual([]);
  });

  // 換過 repo、又按了一次（被取代）的那次失敗不說：test_settle_theFirstPushFailingAfterASwitchAndBack_… 釘著

  it("test_settle_aPushSucceedingAfterSwitchingAway_saysNothing_andIsNotKept", async () => {
    const { container } = await renderApp();
    const push = await startPush(container);
    await openRecent(container, "/tmp/other", OTHER);
    expect(switchedAway()).toHaveLength(1);
    reads().forEach((m) => m.mockClear());

    await act(async () => push.resolve({ success: true, upstream_set: null }));
    await waitFor(() => expect(transfers()).toBe(0));
    await act(async () => {});
    expect(useNoticeStore.getState().notice).toBeNull();
    expect(mocked.getGraph).not.toHaveBeenCalled();
    expect(switchedAway()).toEqual([]);
  });

  it("test_settle_aPushWithoutASwitch_keepsNothing_whetherItSucceedsOrFails", async () => {
    const { container } = await renderApp();
    const ok = await startPush(container);
    await act(async () => ok.resolve({ success: true, upstream_set: null }));
    await waitFor(() => expect(transfers()).toBe(0));
    expect(switchedAway()).toEqual([]);

    await waitFor(() => expect(pushButton(container).disabled).toBe(false));
    const failed = await startPush(container);
    await act(async () => failed.reject({ code: "NETWORK_ERROR" }));
    await waitFor(() => expect(topbarText(container)).toBe("Push failed. Network error."));
    // 只說一次、焦點還給 Push：被當成換過 repo 的話會再說一次、帶 from: null
    expect(useNoticeStore.getState().notice?.from).toBe("push");
    expect(switchedAway()).toEqual([]);
  });

  // 關視窗等待中：後端先送 close-cancelled、再回 IPC 結果，兩者走不同通道、到前端的順序不保證。兩種順序最後都是
  // 具體那句：通用句先到就被蓋掉；具體句先到時，close-cancelled 看到站牌已經不是等待提示就不動
  it("test_settle_aSwitchedAwayFailure_replacesTheGenericLineOfAClosingRound", async () => {
    const { container } = await renderApp();
    const push = await startPush(container);
    await openRecent(container, "/tmp/other", OTHER);
    await emit("transport:close-pending", { close_id: 3 });
    expect(useNoticeStore.getState().notice?.tone).toBe("wait");

    await emit("transport:close-cancelled", { op: "push" });
    expect(topbarText(container)).toBe("Push failed.");
    await act(async () => push.reject({ code: "NETWORK_ERROR" }));
    await waitFor(() => expect(topbarText(container)).toBe("Push failed. Network error."));
  });

  it("test_settle_aSwitchedAwayFailure_arrivingFirst_isNotReplacedByTheGenericLine", async () => {
    const { container } = await renderApp();
    const push = await startPush(container);
    await openRecent(container, "/tmp/other", OTHER);
    await emit("transport:close-pending", { close_id: 4 });

    await act(async () => push.reject({ code: "NETWORK_ERROR" }));
    await waitFor(() => expect(topbarText(container)).toBe("Push failed. Network error."));
    expect(mocked.cancelPendingClose).toHaveBeenCalledWith(4);
    await emit("transport:close-cancelled", { op: "push" });
    expect(topbarText(container)).toBe("Push failed. Network error.");
  });

  // ---------- after a success ----------

  it("test_settle_aSuccessfulPull_rereadsTheStatusBranchesAndRepoInfoOnce_andWritesThem", async () => {
    const { container } = await renderApp();
    // stats 已經有了：側欄不會自己去讀，讀了就是收尾讀的
    act(() => useRepoStore.setState({ branchStats: { main: { ahead: 0, behind: 0 } } }));
    const pull = await startPull(container);
    reads().forEach((m) => m.mockClear());
    mocked.getGraph.mockResolvedValue(NEW_GRAPH);
    mocked.getStatus.mockResolvedValue(NEW_STATUS);
    mocked.listBranches.mockResolvedValue(NEW_BRANCHES);
    mocked.getRepoInfo.mockResolvedValue(NEW_INFO);

    await act(async () => pull.resolve({ commits_added: 1 }));
    await waitFor(() => expect(useRepoStore.getState().repoInfo).toBe(NEW_INFO));
    await waitFor(() => expect(mocked.getBranchStats).toHaveBeenCalledWith(REPO, ["main"]));
    expect(useRepoStore.getState().workingTreeStatus).toBe(NEW_STATUS);
    expect(useRepoStore.getState().branches).toBe(NEW_BRANCHES.branches);
    expect(useGraphStore.getState().graphData).toBe(NEW_GRAPH);
    for (const m of [mocked.getStatus, mocked.listBranches, mocked.getRepoInfo]) {
      expect(m).toHaveBeenCalledTimes(1);
      expect(m).toHaveBeenCalledWith(REPO);
    }
  });

  // 照背景的處理：讀不到留著舊清單，Changes 與側欄不說讀不到
  it("test_settle_theStatusAndBranchesUnreadableAfterAPush_keepTheListsOnScreen", async () => {
    const { container } = await renderApp();
    act(() => useRepoStore.setState({ branches: [LOCAL_MAIN] }));
    const push = await startPush(container);
    mocked.listBranches.mockClear();
    mocked.getStatus.mockRejectedValue({ code: "GIT_ERROR" });
    mocked.listBranches.mockRejectedValue({ code: "GIT_ERROR" });

    await act(async () => push.resolve({ success: true, upstream_set: null }));
    await waitFor(() => expect(mocked.listBranches).toHaveBeenCalledWith(REPO));
    await act(async () => {});
    const s = useRepoStore.getState();
    expect([s.workingTreeStatus, s.statusError]).toEqual([CLEAN, false]);
    expect([s.branches, s.branchesError]).toEqual([[LOCAL_MAIN], false]);
  });

  // 舊的 ↑↓ 先清掉再讀：讀不到時不留著傳輸之前的數字
  it("test_settle_theBranchCountsUnreadableAfterAPull_areNotLeftStale", async () => {
    const { container } = await renderApp();
    act(() => useRepoStore.setState({ branches: [LOCAL_MAIN], branchStats: { main: { ahead: 5, behind: 0 } } }));
    const pull = await startPull(container);
    mocked.listBranches.mockResolvedValue(NEW_BRANCHES);
    mocked.getBranchStats.mockRejectedValue({ code: "GIT_ERROR" });

    await act(async () => pull.resolve({ commits_added: 1 }));
    await waitFor(() => expect(mocked.getBranchStats).toHaveBeenCalledWith(REPO, ["main"]));
    await act(async () => {});
    expect(useRepoStore.getState().branchStats.main).toBeUndefined();
  });

  // 只寫結論：commit 那句「Your commit is saved.」在這裡是錯的。repo 資訊照樣 fail closed（推拉停用），新的 graph 不套
  it("test_settle_theRepoInfoUnreadableAfterAPush_saysGraphReloadFailed_andKeepsTheOldGraph", async () => {
    const { container } = await renderApp();
    const push = await startPush(container);
    mocked.getGraph.mockResolvedValue(NEW_GRAPH);
    mocked.getRepoInfo.mockRejectedValue({ code: "GIT_ERROR" });

    await act(async () => push.resolve({ success: true, upstream_set: null }));
    await waitFor(() => expect(topbarText(container)).toBe("Graph reload failed."));
    expect(useRepoStore.getState().repoInfo).toBeNull();
    expect(useGraphStore.getState().graphData?.truncated).toBe(false);
  });

  // ---------- after a failure ----------

  it("test_settle_aFailedPush_rereadsAllButTheRepoInfo_andAGraphFailureLeavesTheFailureLine", async () => {
    const { container } = await renderApp();
    const push = await startPush(container);
    reads().forEach((m) => m.mockClear());
    mocked.getGraph.mockRejectedValue({ code: "GIT_ERROR" });

    await act(async () => push.reject({ code: "NETWORK_ERROR" }));
    await waitFor(() => expect(mocked.listBranches).toHaveBeenCalledWith(REPO));
    await act(async () => {});
    for (const m of [mocked.getGraph, mocked.getAheadBehind, mocked.getStatus, mocked.listBranches]) {
      expect(m).toHaveBeenCalledTimes(1);
    }
    expect(mocked.getRepoInfo).not.toHaveBeenCalled();
    expect(topbarText(container)).toBe("Push failed. Network error.");
  });

  // checkout 寫到一半失敗時 index 與 ref 都沒動、watcher 沒有收尾事件，工作目錄與追蹤 ref 卻可能變了
  it("test_settle_aFailedPull_writesWhatItRereads_butNotTheRepoInfo", async () => {
    const { container } = await renderApp();
    const pull = await startPull(container);
    mocked.getGraph.mockResolvedValue(NEW_GRAPH);
    mocked.getStatus.mockResolvedValue(NEW_STATUS);
    mocked.listBranches.mockResolvedValue(NEW_BRANCHES);
    mocked.getRepoInfo.mockResolvedValue(NEW_INFO);

    await act(async () => pull.reject({ code: "CONFLICT" }));
    await waitFor(() => expect(useGraphStore.getState().graphData).toBe(NEW_GRAPH));
    expect(useRepoStore.getState().workingTreeStatus).toBe(NEW_STATUS);
    expect(useRepoStore.getState().branches).toBe(NEW_BRANCHES.branches);
    expect(useRepoStore.getState().repoInfo).toBe(INFO);
    expect(topbarText(container)).toBe("Can't fast-forward. Merge manually.");
  });
});
