# CHANGELOG

[English](CHANGELOG_EN.md)

本檔記錄 README 的重大變更。格式參考 [Keep a Changelog](https://keepachangelog.com/zh-TW/)，版本號採日期格式（YYYY-MM-DD）。

開源之前的開發在私有 repo `kira-app` 進行：條目裡的「kira-app PR #N」與 commit hash 指的是那邊，公開 repo 的 PR 從 #1 重新編號。

## [2026-12-28] — Pull 與切分支不再弄丟沒進版控的本機檔與沒推的 commit；先停工自己用兩週

### 新增

- 「被擋下時怎麼辦」：站牌寫「Move local files first.」「Can't fast-forward. Merge manually.」「Branch is locked.」時各要做什麼、為什麼不要改用終端機的 `git pull`，以及還是擋不住的情況

### 調整

- 「現況」補上目前先停工自己用，到 2027-01-11 再決定下一步（指標與規則在 `docs/PRD.md`「成功指標與觀察期」）

### 技術細節（不進 README，留 CHANGELOG 記錄）

- Pull 與切分支會蓋掉或刪掉沒進版控的本機檔（未追蹤，或被忽略的，例如 `.env`）時一律擋下，強制切換也一樣：檔案與本機分支都不動，站牌寫「Move local files first.」。以前會不出聲弄丟的有：對方有同名的檔時，被忽略的檔（一般切換與 pull）；本機資料夾裡有這種檔、對方是同名的檔，以及 submodule 被移除或改成一般資料夾（切換與 pull 都會，整個資料夾刪掉）；強制切換還會刪掉本機放在追蹤中路徑上的資料夾
- 上面這種情況 pull 回 `CHECKOUT_CONFLICT`，不再跟分叉一樣回 `CONFLICT`：站牌對分叉寫「Merge manually.」，照做去終端機跑 git pull，被忽略的檔照樣會被蓋掉
- Pull 途中別的工具切走分支：Pull 停下，檔案與本機分支都不動（遠端追蹤 ref 已更新），回 `HEAD_CHANGED`，站牌寫「Branch changed. Try again.」。以前照切過去的分支判斷能不能快轉，移動的卻是原本的分支：上面沒推的 commit 會從分支上消失（只剩 reflog 找得到），還回報成功、把人切回去。寫檔途中也鎖著分支，別的工具這時在上面 commit 會失敗，不會成功之後被蓋掉。已經開始寫檔才切走的還擋不住：commit 不會掉，但拉下來的檔會落在切過去的分支的工作目錄裡
- 分支已經被鎖住時，pull 不動檔案，回 `BRANCH_LOCKED`，站牌寫「Branch is locked.」。寫檔途中被強制結束或斷電會留下這個鎖檔，要自己刪（步驟在 README）
- 切到別的 worktree 正在用的分支（停在上面，或在它上面 rebase、bisect 到一半）：先擋下，回 `BRANCH_IN_USE`，站牌寫「Open in another worktree.」。以前停在上面的也回報失敗，但工作目錄與 index 已經換成那個分支的內容，接著 commit 會放到原本的分支上；HEAD 是 detached，或對方在 rebase、bisect 途中時，連失敗都不報、直接切過去

## [2026-12-16] — 被立刻結束切斷的 pull 不動追蹤 ref，藏起視窗之後再關照樣藏，換過 repo 的傳輸失敗與 REPO_BUSY 的原因都寫上站牌

### 技術細節（不進 README，留 CHANGELOG 記錄）

這段沒有 README 的變更：README 只寫到「傳輸期間視窗照常回應」，下面幾條都不影響那句。

- pull 更新追蹤 ref 與 `FETCH_HEAD`、照 `remote.<name>.prune`（沒設看 `fetch.prune`）prune，都移進寫本機的那一段：立刻結束不會切在它們中間，pull 在下載之後被擋下（回 `CANCELLED`）時，追蹤 ref、`FETCH_HEAD`、工作目錄都不動。以前 pull 用 libgit2 的 fetch 一次做完下載與更新追蹤 ref，更新的那幾毫秒在網路段裡，立刻結束切在那一刻會留下 `.lock`，之後的 pull 一直失敗；現在拆成下載、斷線、進寫本機段、更新追蹤 ref、prune。還在網路段、切到時可能留下 lock 的有兩處，SPEC「結束與關視窗」有寫，都要手動刪：push 更新本機追蹤 ref 的那一刻（libgit2 的 push 沒有拆開的介面），留下的 `refs/remotes/<remote>/<branch>.lock` 讓之後的 pull 一直失敗；pull 下載完寫 shallow 清單的那一刻，留下的 `.git/shallow.lock` 讓之後每次有新東西的 pull 第一次失敗、再按一次才成功
- 視窗藏起來等寫完的期間再收到關閉（連點、⌘W 連按、藏起來之前就排著的事件），照樣藏、不放行。以前這一下會放行，程式在結束流程裡等寫完，視窗凍在畫面上，正是藏視窗要避免的
- push 或 pull 進行中換到別的 repo，那次之後才失敗時，照樣把失敗句放上站牌，焦點不還給這時開著的 repo 的按鈕；成功不出聲。失敗句不說是哪個 repo：帶名字的句子在最窄的站牌放不下。以前換過 repo 的那次，結果整個不顯示。換回原來的 repo、又按了同一種操作的話，舊的那次算被取代，它的失敗不顯示：同一個 repo 的傳輸排同一把寫入鎖，新的一定比較晚結束。站牌只有一格，晚到的失敗句會蓋掉目前 repo 較新的失敗句
- stage、commit、分支操作碰上同一個 repo 的 push / pull 回 `REPO_BUSY` 時，失敗句多一句說明「Wait for the push or pull.」（例：「Stage failed. Wait for the push or pull.」），建立分支的失敗照樣寫在對話框裡。以前只寫「Stage failed.」，看不出等傳輸跑完就能做；2026-10-26 那條的「照各操作既有的失敗提示」從這裡起不再是這樣
- 還沒移植成 v8 的三個元件（共用按鈕與首頁近期清單的顏色變化、Clone 的進度條），transition 明寫 `ease-out`：沒寫曲線時用的是 Tailwind 的預設值，跟 `ease-in-out` 相同，不符動態規範

## [2026-12-10] — 現況改成發版前、更新 v8 移植進度；傳輸正在寫本機時再關一次改成藏起視窗等寫完，在外面換了分支時停用 Pull / Push

### 調整

- 「現況」的開發階段從「Pre-MVP，後端 git core 已就位，前端 UI 進行中」改成「發版前」：表列的功能都做完、可以用了，只是還沒發第一版，原本的寫法已經不符。剩下的寫明是 v8 設計移植的最後一段（對話框、Clone、首頁）與發版前的整體驗證
- 模組表「v8 設計移植」那一列：側欄、右欄、diff 已經移植完，從「接著做」移到「完成」；接著做的補上 Clone 與首頁

### 技術細節（不進 README，留 CHANGELOG 記錄）

- 等待提示亮著時再關一次，那一刻要是有傳輸正在寫本機（pull 的 checkout 與移動分支、push 寫 upstream 設定），這次關閉改成擋下、先把視窗藏起來，等最後一個寫入結束程式才結束；沒有東西在寫時照舊直接結束。以前這次關閉會放行，程式在結束流程裡等寫完，視窗要到那之後才收掉，於是凍在畫面上沒有反應、直到寫完（可能好幾秒），容易讓人強制結束、留下寫到一半的 checkout。⌘Q 與從 Dock 結束擋不下來，照舊在結束前等寫完，這段期間視窗沒有反應
- 站牌上的分支跟 Push 要用的分支對不上時，Pull 與 Push 都停用，title 寫「Branch changed outside Kira — Refresh to update」。有 push 或 pull 在跑時（不管哪個 repo），背景 refresh 會略過，只有 watcher 的事件照樣重讀 repo 資訊，這時在終端機 git switch，工具列的 Push 知道新分支，站牌（分支名讀自 graph）還寫舊的：以前站牌寫 main、Push 照樣能按，按下去推的卻是 feature，也不設 upstream，領先與落後的計數也還是 main 的。使用者自己按的 Refresh 不受傳輸影響、會重讀 graph，最後一個傳輸結束時補的那次 refresh 也會，兩邊對上、按鈕就恢復。只在站牌有畫出 HEAD 時才比，graph 還沒載入或讀不到 HEAD 時不比

## [2026-10-26] — push / pull 移出主執行緒，關視窗等傳輸跑完

### 調整

- 設計抉擇「git2-rs 而非 shell out git CLI」那句改寫：push / pull 也改成 async command 了，原本的「還是同步 command，改成 async 排在後續工作」已經不對。順便寫出傳輸中關視窗會怎樣（先擋下、跑完自己關；再關一次立刻結束，只切網路）：以前 push 佔著主執行緒，關視窗本來就只能排在它後面；現在視窗照常回應，關的時候 Kira 怎麼處理要寫出來

### 技術細節（不進 README，留 CHANGELOG 記錄）

- 同一個 repo 的 stage、commit、分支操作碰上 push / pull 正拿著寫入鎖時不等，回 `REPO_BUSY`，照各操作既有的失敗提示：這些是同步 command、跑在主執行緒，等鎖就是整個視窗卡到傳輸結束
- ⌘Q 擋不下來，就在結束前等傳輸跑完。關視窗擋得下來：站牌換成黃色的等待提示（「Closing after the push.」），傳輸都成功才自動關；有一個失敗就取消、換成失敗句，不讓人以為推上去了。立刻結束只切網路段，pull 正在 checkout 的話寫完才結束，不會留下寫一半的工作目錄。500ms 內連點兩下關閉算一下
- push / pull 回 `AUTH_FAILED`（會登出）只剩一種情況：拿交出去的那把 token 問 GitHub 的 `/user`，回 401。以前撤銷的 token 被說成「Network error.」、一直留在 keychain；遠端回 401 卻沒給能用的認證方式時反而登出——這種現在回新碼 `ACCESS_DENIED`（「Push failed.」），不登出
- push / pull 結束不管成功失敗，都重讀 status 與分支：pull 的 checkout 寫到一半失敗時 index 與 ref 都沒動，watcher 沒有事件可報

## [2026-10-09b] — diff 移出主執行緒，送到畫面的量有上限

### 調整

- 設計抉擇「git2-rs 而非 shell out git CLI」那句改寫：diff 已經改成 async command、在 thread pool 上算，一次送到畫面的量也設了上限（超過的檔整檔收合，只列檔名與大小）；push / pull 還是同步 command，改成 async 仍排在後續工作。同日稍早那版寫的是兩件都還沒做

### 技術細節（不進 README，留 CHANGELOG 記錄）

- 顯示上限：單檔 2,000 行或 128K 字元，整個 commit 5,000 行或 256K 字元。依路徑順序逐檔決定，自己超過單檔上限、或加上去會超過總量的檔整檔收合，後面放得下的檔照送；頂端橫幅寫出幾個檔沒顯示、各是什麼原因。PR 的 diff 套同一套
- 算字元不算 UTF-8 位元組：同樣 60,300 字，中文的排版繪製只比英文多約 15%，算位元組的話中文會提早三倍收合。字元照實際送出的文字數，不合法的 UTF-8 每段換成一個 U+FFFD、算一個字——只數 UTF-8 開頭位元組的話，整行 0x80 不管多長都只算 1 個字，惡意 commit 能讓整個檔繞過上限
- 移出主執行緒之後，前端丟掉的請求後端照樣在算，所以加了一道閘：同時只算一個 diff，排隊中已經被新選取取代的直接跳過
- 按住方向鍵瀏覽 commit 時，大 diff（超過 500 行或 32K 字元）等放開才畫，小 diff 照樣即時預覽；超過 2,000 字元的行不上色（壓縮過的 JS 那種單行，上色後畫完要慢約 4 倍）
- 驗證（release 版，點下 commit → diff 畫完，5 次的中位數）：yarn.lock 大改 530 → 63ms、package-lock.json 大改 797 → 64ms（都被收合）；上限內最壞的情境（500 個檔剛好用滿 5,000 行）417ms

## [2026-10-09] — 更正 IPC 入口、執行緒與主題的過時敘述，補上 v8 移植進度

### 調整

- 系統架構與設計抉擇兩處「唯一接受路徑的入口是 `git_open_repo`」改寫：這個 command 早就不在了，路徑現在只從 Rust 端的原生檔案選擇器（開 repo、選 clone 目的地）或近期清單（`git_open_recent_repo`）進來。「日後若要綁 OS file picker 也只需動那 1 個」一併拿掉——已經綁了
- 設計抉擇「libgit2 是 sync API 但走 Tauri 的 thread pool 不阻塞 UI」是錯的：Tauri 的同步 command 跑在主執行緒，大 diff、push / pull 會卡住畫面。改成照實寫，並註明改成 async command 已經排進後續工作
- 模組表「視覺打磨」的 ink/paper 雙 theme 改為 light / dark（v8 Phase 3 起就換了）
- 模組表新增「v8 設計移植」一列（殼層、路線圖完成；側欄 / 右欄 / diff 與對話框接著做）；「安全護欄」補上路線圖的交叉與訊息長度上限
- 技術棧「UI 樣式」改為 v8 設計基準 CSS + Tailwind CSS（移植過渡期）；專案結構補上 `src/styles/`
- 英文版 Reflections 那句「把 capability 從 7 個入口收斂到 1 個」拿掉數字，跟中文版一樣——現在收路徑的入口不只一個

### 技術細節（不進 README，留 CHANGELOG 記錄）

- 4b 的品質流水線（串聯式：程式碼檢查 → 簡化 → 安全檢查 → 最終驗證）加了三道上限：站牌的訊息最多 4 行（最小視窗的 graph 區只有 388px，4 行時任何一列的上方或下方都放得下）、進 DOM 的訊息最多 1000 個 UTF-16 單位（舊 graph 截在 50 字，v8 交給 CSS 之後，惡意 repo 的超長訊息會整段進 DOM）、橋的預算（搜尋量 2,000 萬 / 洞 5 萬，拿 git/git 1000 列的 18,331 個洞校準，實測捲動每格都在 50ms 內）
- 不在主執行緒跑的只有 GitHub 的網路指令、clone，以及開 repo / 選 clone 目的地的兩個對話框；本機的 git 指令（graph、diff、push / pull 等）都還是同步 command
- 驗證：與設計基準逐像素比對，224/224 格 0 差異

## [2026-10-08] — Graph 換成 v8 路線圖，技術棧拿掉 D3.js

### 調整

- 技術棧「Graph 渲染」從 D3.js + SVG（7）改為 React + SVG——graph 換成 v8 路線圖（HTML 列 + SVG 路線層）。`d3` 其實從來沒有被任何程式 import，這次一併從 `package.json` 移除，繼續寫 D3.js 是事實錯誤
- 模組表「Commit Graph 渲染」括號改寫成現在的畫法；專案結構的元件目錄 `CommitGraph` 改名為 `Graph`

### 技術細節（不進 README，留 CHANGELOG 記錄）

- v8 Task 16 Phase 4（4a：kira-app PR #42；4b）：走線照設計基準的 0 / 45 / 90° 規則（組合 A 加列界匯流，交叉處在下層直段挖洞成橋）、每站的 ref 依字元預算收合、金箔「你在這裡」與漣漪；graph 區與設計基準逐像素比對 0 差異

## [2026-07-30] — T15f Motion，技術棧與動畫敘述校正

### 調整

- 技術棧「動畫」列從 Framer Motion（規劃中）改為 CSS transitions + @keyframes——T15f 的 Framer Motion go/no-go 判定 no，純 CSS 全覆蓋、零動畫依賴。繼續標「規劃中」會讓讀者以為未來仍打算引入
- 技術棧 Zustand 版本從 4 改為 5——`package.json` 實際是 5.0.12，標 4 是事實錯誤
- 核心理念「動畫是資訊」的舉例改寫——原文宣稱「Commit 進入、branch 分叉、merge 收合都有對應的動態語意」，**三者皆未實作**。改為實際 ship 的面板進場與 hover 回饋，並補上「離場刻意不做動畫」這個反面案例，它比正面舉例更能說明原則被認真執行

### 技術細節（不進 README，留 CHANGELOG 記錄）

- T15f（kira-app PR #36）：`@keyframes kira-fade-in`（專案第一個 keyframes）+ tab panel 200ms 進場 fade + 3px 上移 + FileItem/PRItem hover 100ms。調性定案「紙感克制 + 頻率分層」——高頻互動 100-120ms、低頻狀態變化 200-300ms、只動 `opacity` 與 `transform`（走 GPU compositing）、刻意不用 scale
- 品質檢查抓到一條靜默錯誤：裸寫 `transition-colors` 會 fallback 到 `--default-transition-timing-function`，而 Tailwind 把該值設成與 `--ease-in-out` 完全相同的曲線——三處 hover 實際跑的是 ease-in-out，違反「曲線一律 ease-out」的定案。已補顯式 `ease-out`，並把這個陷阱寫進 `CLAUDE.md` 技術約束避免再犯
- 本輪一併補記 2026-05-21 漏掉的「隨想」章節（見下方該條目）

## [2026-06-08b] — T15 視覺打磨（a–d），Graph 重繪 + 雙 theme 校準

### 新增

- 「視覺打磨」列——T15a-d 四輪收尾的總結：共用 Button/Skeleton/EmptyState/ErrorBanner 元件、Graph bullseye node + pill ref labels、ink/paper 雙 theme 校準
- ThemeSwitcher 補進 components 清單——T9 已加入但 README 漏列

### 技術細節（不進 README，留 CHANGELOG 記錄）

- T15a Rhythm Pass（kira-app PR #29）：Button 元件 + badge semantic tokens + row height 統一
- T15b Graph Craft（kira-app PR #31，修正 5 項）：bullseye node shape + pill ref labels + bezier 40% + diff overflow scroll + flex min-w-0 layout fix + memo comparator stale render fix + BranchRef is_remote
- T15c State Design core（kira-app PR #30）：Skeleton/EmptyState/ErrorBanner + cn() utility
- T15d Theme Parity（kira-app PR #32）：8 graph-specific CSS tokens，paper theme 深底淺字 badge 策略，merge subject textMuted→textTertiary

## [2026-06-08] — T14 完成，現況表全面更新

### 新增

- 「自動重刷」列——T9d 的 file watcher 監聽 `.git` 目錄，terminal 下 commit / reset / pull 時 Kira 自動跟上，不用手動按 refresh
- 「安全護欄」列——T14 三波強化的總結：unstaged file cap 防大 repo 拖垮 UI、checkout dirty-check 阻擋髒目錄切換、PR enrichment concurrency cap 避免 GitHub API 打爆
- `watcher.rs` 進專案結構圖——fs 模組不再只有 `recent_repos.rs`
- DiffViewer 補進 components 清單——T12c 抽出 `DiffFilesList` 後 DiffViewer 已是獨立子目錄，原先漏列

### 調整

- PR 面板狀態從 🚧 升為 ✅——T12a/b/c 三階段全部合併（IPC + patch parser → 列表 UI → diff UI），描述加上 diff 功能

## [2026-05-28]

### 新增

- 「現況」表加上 Branch 操作（checkout / create / delete）與 Clone Modal + Recent Repos Sidebar 兩列，標「✅」——T10 branch 操作 + T11a/T11b clone + T13a/T13b sidebar 已在 kira-app PR #11-#20 併進 main
- 「現況」表的 PR 面板從「⏳」改為「🚧 PR 待 merge」，補上「列表 + review/CI badge」描述——T12a（後端 IPC + patch parser）與 T12b（PR list UI + review/CI 徽章 + tab 切換）分別為 kira-app PR #21 與 #22，CI 綠等待 merge
- 專案結構新增 `github/`（auth + pr + patch_parser）、`fs/recent_repos.rs`、`git/branch.rs`、`git/clone.rs`——這些模組在 T10-T13 陸續加入，README 一直沒跟上

## [2026-05-21] — 新增「隨想」章節（補記）

> 當時漏記，2026-07-30 回頭補上。

### 新增

- 「隨想」章節（中英雙版，README.md +18 行 / README_EN.md +22 行）——談 AI 時代 Git 工具的定位：執行可以外包（commit message、rebase 指令、conflict 解法，AI 都能代勞），理解不能（拓撲、分支關係、為什麼某個 rebase 會丟東西，必須自己看）。同時補上 Non-goals 沒講清楚的切割線：不是「CLI 已經很順手」，而是「執行 vs 理解」

## [2026-05-06]

### 調整

- 「現況」表把 Diff Viewer 與 GitHub OAuth Device Flow 兩列從「🚧 PR 待 merge」改成「✅」——kira-app PR #3 + #4 已併進 main（merge commits `993876b` / `d4917e5`），cargo 126 tests + RTL 32 tests + 品質流水線全綠，OAuth flow 主路徑（modal 顯示、瀏覽器授權、polling、token 入 keyring、username 顯示）已通過 dev smoke

## [2026-05-03]

### 新增

- 「現況」表加上 Commit Graph 渲染、Staging Area UI、Push / Pull + transfer progress 三項——這三條已併進 main，從原本的「🚧」改成「✅」，讓讀者一眼看出 Kira 已經能做哪些動作
- 「現況」表加上 Diff Viewer 與 GitHub OAuth Device Flow 兩列，標「🚧 PR 待 merge」——CI 已綠、等手動 dev smoke 收尾就會進 main，預告下一波讀者會多看到什麼
- 專案結構補上 `src/components`、`src/stores`、`src/lib`、`src/tests` 四個前端子目錄，以及後端的 `git/remote.rs`（Push/Pull/Fetch 路徑）——原本只列鷹架階段的 `App.tsx`，跟實際 repo 落差太大

### 調整

- 技術棧拿掉 D3.js 與 Zustand 後面的「（規劃中）」標籤——兩者已實際進 `package.json`，再標規劃中會誤導讀者
- Framer Motion 維持「（規劃中）」——尚未進 dependencies，誠實標出
