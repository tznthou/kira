mod commands;
mod error;
mod fs;
mod git;
mod github;
mod state;
mod transport_gate;

use commands::app::{app_cancel_close, app_close_now};
use commands::clone_dest::pick_clone_dest;
use commands::fs::recent_repos_get;
use commands::git::{
    git_checkout_branch, git_clone_cancel, git_clone_start, git_commit, git_create_branch,
    git_delete_branch, git_get_ahead_behind, git_get_branch_stats, git_get_diff, git_get_graph,
    git_get_repo_info, git_get_status, git_list_branches, git_open_recent_repo,
    git_pick_and_open_repo, git_pull, git_push, git_stage_all, git_stage_file, git_unstage_all,
    git_unstage_file,
};
use commands::github::{
    github_get_auth_status, github_get_pr_diff, github_get_prs, github_logout, github_poll_token,
    github_start_device_flow,
};
use git::clone_registry::CloneRegistry;
use state::{ActiveWatcher, DiffGate, PendingCloneDestLock, RepoRegistry};
use std::sync::Arc;
use std::time::Instant;
use tauri::{Manager, RunEvent, WindowEvent};
use transport_gate::{AppOutput, CloseDecision, TransportGate};

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let app = tauri::Builder::default()
        .manage(RepoRegistry::new())
        .manage(CloneRegistry::new())
        .manage(PendingCloneDestLock::new())
        .manage(ActiveWatcher::new())
        .manage(DiffGate::new())
        .manage(Arc::new(TransportGate::new()))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        // 關視窗（紅色按鈕、⌘W、Windows / Linux 的 × 與 Alt+F4）擋得下來：有 push / pull 在跑就先擋下、
        // 站牌顯示等待提示。時刻在這裡取（單調時鐘）：防手震量的是兩次 handler 之間的間隔
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                let gate = window.state::<Arc<TransportGate>>();
                match gate.on_close_requested(Instant::now()) {
                    CloseDecision::Allow => {}
                    CloseDecision::Block => api.prevent_close(),
                    // 立刻結束、還在寫本機：擋下關閉、藏起視窗，主執行緒回到事件迴圈，視窗才真的收掉；寫完由閘結束程式
                    CloseDecision::Hide => {
                        api.prevent_close();
                        let _ = window.hide();
                    }
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            git_pick_and_open_repo,
            git_open_recent_repo,
            git_get_graph,
            git_get_diff,
            git_get_status,
            git_stage_file,
            git_unstage_file,
            git_stage_all,
            git_unstage_all,
            git_commit,
            git_push,
            git_pull,
            git_get_ahead_behind,
            git_get_repo_info,
            git_list_branches,
            git_get_branch_stats,
            git_create_branch,
            git_delete_branch,
            git_checkout_branch,
            github_start_device_flow,
            github_poll_token,
            github_logout,
            github_get_auth_status,
            github_get_prs,
            github_get_pr_diff,
            recent_repos_get,
            pick_clone_dest,
            git_clone_start,
            git_clone_cancel,
            app_cancel_close,
            app_close_now,
        ])
        .setup(|app| {
            // 閘要送事件、叫回視窗、結束程式：manage 的時候還沒有 AppHandle，在這裡接上
            app.state::<Arc<TransportGate>>()
                .set_output(Box::new(AppOutput(app.handle().clone())));
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("error while building tauri application");
    // ⌘Q / Dock 的結束擋不下來（預設選單的 Quit 是 terminate:）：Exit 時在這裡等在跑的 push / pull 跑完。
    // Builder::run 不給 callback，所以拆成 build + run
    app.run(|app, event| {
        if let RunEvent::Exit = event {
            app.state::<Arc<TransportGate>>().on_exit();
        }
    });
}
