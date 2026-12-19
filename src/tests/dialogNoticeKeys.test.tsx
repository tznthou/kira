import { describe, it, expect, vi, beforeEach, afterEach } from "vitest";
import { act, cleanup, fireEvent, render, waitFor } from "@testing-library/react";
import { CheckoutConfirmDialog } from "@/components/BranchList/dialogs";
import { CloneRepoModal } from "@/components/CloneRepo/CloneRepoModal";
import { focusBack } from "@/lib/focusBack";

// 全窗對話框開著時，站牌的等待提示浮在遮罩上（關視窗時有傳輸在跑）：Tab 要繞得到它的 Keep open；
// 焦點在提示裡時 Esc 是給提示的，對話框不理——Clone 的關閉 = 取消 clone，待關照樣留著、push 跑完照樣自動關。
// 其他時候 Esc 照舊關：點過卡片裡不能取得焦點的地方、或按過按鈕（macOS 的 WebKit 不給按鈕焦點），焦點在 body
vi.mock("@/lib/tauri", async () => {
  const actual = await vi.importActual<typeof import("@/lib/tauri")>("@/lib/tauri");
  return { ...actual, pickCloneDest: vi.fn(), cloneStart: vi.fn(), cloneCancel: vi.fn(), getRepoInfo: vi.fn() };
});
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn(() => Promise.resolve(() => undefined)) }));

import { cloneCancel, cloneStart, pickCloneDest } from "@/lib/tauri";

const mocked = {
  pickCloneDest: vi.mocked(pickCloneDest),
  cloneStart: vi.mocked(cloneStart),
  cloneCancel: vi.mocked(cloneCancel),
};

// 站牌的等待提示：在對話框外、DOM 順序在前（app 裡它在 .app 的站牌，對話框掛在 root 或側欄）
function WaitingNotice() {
  return (
    <div className="notice wait" id="notice" role="status">
      <span className="notice-text" id="notice-text">
        <b>Closing after the push.</b>
      </span>
      <button className="notice-keep" id="notice-keep" type="button">
        Keep open
      </button>
    </div>
  );
}

const keepOpen = () => document.getElementById("notice-keep") as HTMLButtonElement;
const tab = (shiftKey = false) => fireEvent.keyDown(window, { key: "Tab", shiftKey });
const esc = () => fireEvent.keyDown(window, { key: "Escape" });
// 焦點回到 body：jsdom 不讓 disabled 的元素失去焦點（clone 開始後網址欄停用，焦點卡在它上面；WebKit 會交回 body），
// 借一顆暫時的按鈕聚焦再 blur
const focusThePage = () => {
  const tmp = document.createElement("button");
  document.body.appendChild(tmp);
  tmp.focus();
  tmp.blur();
  tmp.remove();
};

describe("dialogs while the waiting notice stands above them", () => {
  beforeEach(() => {
    Object.values(mocked).forEach((m) => m.mockReset());
    mocked.pickCloneDest.mockResolvedValue({ dest: "/tmp/dest" });
    mocked.cloneStart.mockResolvedValue({ clone_id: "c1" });
    mocked.cloneCancel.mockResolvedValue({ cancelled: true });
  });

  afterEach(() => {
    cleanup();
  });

  it("test_branchDialog_tabCycleReachesKeepOpen_bothWays", () => {
    const { getByText } = render(
      <>
        <WaitingNotice />
        <CheckoutConfirmDialog branchName="feature" busy={false} onConfirm={vi.fn()} onCancel={vi.fn()} />
      </>,
    );
    const cancel = getByText("Cancel");
    const force = getByText("Force");

    force.focus();
    tab();
    expect(document.activeElement).toBe(keepOpen());
    tab();
    expect(document.activeElement).toBe(cancel);
    tab(true);
    expect(document.activeElement).toBe(keepOpen());
    tab(true);
    expect(document.activeElement).toBe(force);
  });

  it("test_branchDialog_tabWithTheFocusOnThePage_pullsItBackToKeepOpen", () => {
    render(
      <>
        <WaitingNotice />
        <CheckoutConfirmDialog branchName="feature" busy={false} onConfirm={vi.fn()} onCancel={vi.fn()} />
      </>,
    );
    focusThePage();
    tab();
    expect(document.activeElement).toBe(keepOpen());
  });

  // 站牌提示的 × / Keep open 走 focusBack：對話框開著時交給對話框本身（不是第一個能按的元素，也不是遮罩底下那顆）
  it("test_branchDialog_focusBackFromOutside_landsOnTheDialogItself", () => {
    render(
      <>
        <button id="outside" type="button">
          Push
        </button>
        <CheckoutConfirmDialog branchName="feature" busy={false} onConfirm={vi.fn()} onCancel={vi.fn()} />
      </>,
    );
    focusBack(document.getElementById("outside"));
    expect(document.activeElement).toBe(document.querySelector('[role="dialog"]'));
  });

  it("test_branchDialog_escOnKeepOpen_leavesTheDialogOpen", () => {
    const onCancel = vi.fn();
    render(
      <>
        <WaitingNotice />
        <CheckoutConfirmDialog branchName="feature" busy={false} onConfirm={vi.fn()} onCancel={onCancel} />
      </>,
    );
    keepOpen().focus();
    esc();
    expect(onCancel).not.toHaveBeenCalled();
  });

  it("test_branchDialog_escWithTheFocusOnThePage_closesIt", () => {
    const onCancel = vi.fn();
    render(
      <>
        <WaitingNotice />
        <CheckoutConfirmDialog branchName="feature" busy={false} onConfirm={vi.fn()} onCancel={onCancel} />
      </>,
    );
    focusThePage();
    expect(document.activeElement).toBe(document.body);
    esc();
    expect(onCancel).toHaveBeenCalledTimes(1);
  });

  it("test_cloneDialog_tabCycleReachesKeepOpen", async () => {
    const { getByText, getByPlaceholderText } = render(
      <>
        <WaitingNotice />
        <CloneRepoModal open onClose={vi.fn()} onOpened={vi.fn()} />
      </>,
    );
    // 表單閒著：網址欄、Choose folder…、Close（Clone 還不能按）
    getByText("Close").focus();
    tab();
    expect(document.activeElement).toBe(keepOpen());
    tab();
    expect(document.activeElement).toBe(getByPlaceholderText("https://github.com/owner/repo.git"));
  });

  // clone 進行中：Esc 的關閉 = 取消 clone
  async function startAClone(utils: ReturnType<typeof render>) {
    fireEvent.change(utils.getByPlaceholderText("https://github.com/owner/repo.git"), {
      target: { value: "https://github.com/octocat/Hello-World.git" },
    });
    fireEvent.click(utils.getByText("Choose folder..."));
    await waitFor(() => expect(utils.getByText("/tmp/dest")).toBeTruthy());
    await act(async () => fireEvent.click(utils.getByText("Clone")));
    await waitFor(() => expect(utils.getByText("Cancel clone")).toBeTruthy());
  }

  it("test_cloneDialog_escOnKeepOpen_doesNotCancelTheClone", async () => {
    const onClose = vi.fn();
    const utils = render(
      <>
        <WaitingNotice />
        <CloneRepoModal open onClose={onClose} onOpened={vi.fn()} />
      </>,
    );
    await startAClone(utils);
    keepOpen().focus();
    esc();
    expect(mocked.cloneCancel).not.toHaveBeenCalled();
    expect(onClose).not.toHaveBeenCalled();
    expect(utils.getByText("Cancel clone")).toBeTruthy();
  });

  it("test_cloneDialog_escWithTheFocusOnThePage_cancelsTheClone", async () => {
    const utils = render(
      <>
        <WaitingNotice />
        <CloneRepoModal open onClose={vi.fn()} onOpened={vi.fn()} />
      </>,
    );
    await startAClone(utils);
    focusThePage();
    expect(document.activeElement).toBe(document.body);
    esc();
    await waitFor(() => expect(mocked.cloneCancel).toHaveBeenCalledWith("c1"));
  });
});
