// 失敗提示文案放不放得下：把候選字串塞進 #notice-text，量 scrollWidth − clientWidth（>0 = 被截）。
// 用法：wk-shot "<基準>?state=signed-out,diverged,error-auth" 1200 800 - notice-fit.js ready
// 最擠的情境 = 最窄視窗 + 帳號位最寬（未登入）+ Pull 帶落後計數（#pull 沒有 min-width）；
// 少了任一項都會量出錯誤的「fits」
// 等待色調（關視窗時有傳輸在跑，2026-10-23）的文字鈕 Keep open 比 × 寬，文字框比較窄：載入的提示是等待色調時
// 量 W 那組，網址換成 ?state=signed-out,diverged,closing（push 進行中）或 …,closing-transfer（工具列閒著）
// room = 放得下時離被截還有多少：工具列左緣 − 站牌的 gap − 提示右緣（文字框會長到剛好容下內容，放得下時
// scrollWidth − clientWidth 恆為 0，量不出餘裕）

(() => {
  const C = [
    ["Push failed.", "Authentication required."],
    ["Push failed.", "Network error."],
    ["Push rejected.", "Pull first."],
    ["Push failed.", "Remote not found."],
    ["Push failed.", "Branch name not allowed."],
    ["Publish failed.", "Branch name not allowed."],
    ["Pull failed.", "Authentication required."],
    ["Can't fast-forward.", "Merge manually."],
    ["Pull failed.", "Commit your changes first."],
    ["Refresh failed.", ""],
    ["Graph reload failed.", "Your commit is saved."],
    ["Couldn't open repository.", ""],
    ["Couldn't open repository.", "It may have been moved or deleted."],
    ["Couldn't open repository.", "It may have moved."],
    ["Couldn't open repo.", ""],
    ["Couldn't open repo.", "It may have moved."],
    ["GitHub sign-in failed.", "Check your network."],
    ["Sign out failed.", "Try again."],
    // 0b：側欄與 Changes 按了才失敗的（站牌提示文案）
    ["Checkout failed.", "Commit or stash first."],
    ["Checkout failed.", "Finish the merge first."],
    ["Checkout failed.", "Branch not found."],
    ["Checkout failed.", "Move local files first."],
    ["Checkout failed.", "Open in another worktree."],
    ["Pull failed.", "Move local files first."],
    ["Pull failed.", "Branch changed. Try again."],
    ["Pull failed.", "Branch is locked."],
    ["Delete failed.", "Unmerged commits."],
    ["Delete failed.", "It has unmerged commits."],
    ["Delete failed.", "Switch branches first."],
    ["Create failed.", "Name already taken."],
    ["Create failed.", "Invalid name."],
    ["Create failed.", "Commit something first."],
    ["Stage failed.", ""],
    ["Unstage failed.", ""],
    ["Stage all failed.", ""],
    ["Unstage all failed.", ""],
    ["Commit failed.", ""],
    ["Commit failed.", "Set your git name and email."],
    // repo 忙碌（push / pull 拿著寫入鎖時按的寫入）：站牌上的七個標題都接同一句；建立的失敗在對話框裡、會換行
    ["Stage failed.", "Wait for the push or pull."],
    ["Unstage failed.", "Wait for the push or pull."],
    ["Stage all failed.", "Wait for the push or pull."],
    ["Unstage all failed.", "Wait for the push or pull."],
    ["Commit failed.", "Wait for the push or pull."],
    ["Checkout failed.", "Wait for the push or pull."],
    ["Delete failed.", "Wait for the push or pull."],
  ];
  // 2026-10-23 決定只留結論句：帶「Close the window again to quit now.」在 1200 最擠情境截 144–210px，
  // 那句改放 tooltip
  const W = [
    ["Closing after the push.", ""],
    ["Closing after the pull.", ""],
    ["Closing after the transfer.", ""],
  ];
  const n = document.getElementById("notice");
  const t = document.getElementById("notice-text");
  const tools = document.querySelector(".tools");
  const gap = parseFloat(getComputedStyle(n.parentElement).columnGap);
  const wait = n.classList.contains("wait");
  const esc = (s) => s.replace(/&/g, "&amp;").replace(/</g, "&lt;");
  return `(${wait ? "waiting tone, Keep open" : "failure tone, ×"})\n` + (wait ? W : C).map(([a, b]) => {
    // 與基準 showNotice 相同：標題與說明之間有一個空格（第一版漏了它，量出來偏寬鬆）
    t.innerHTML = `<b>${esc(a)}</b>${b ? " " + esc(b) : ""}`;
    const over = t.scrollWidth - t.clientWidth;
    const room = tools.getBoundingClientRect().left - gap - n.getBoundingClientRect().right;
    return `${over > 0 ? "CUT " + String(over).padStart(3) + "px      " : "fits room " + room.toFixed(1).padStart(5) + "px"}  ${a} ${b}`;
  }).join("\n") + `\n(text box ${t.clientWidth}px)`;
})()
