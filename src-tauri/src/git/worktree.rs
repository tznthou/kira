//! 切換分支之前的檢查：分支是不是別的 worktree 正在用。兩個 worktree 停在同一個分支時，任一邊 commit 都會讓另一邊的
//! 工作目錄與分支對不上，git 因此不讓切。
//!
//! 不能等 `set_head` 擋：它在 checkout 之後才跑，那時檔案與 index 已經換掉了；HEAD 是 detached 時它不查，
//! 也不管別的 worktree 停在 rebase / bisect 途中（HEAD 暫時 detached，做完會回到原本的分支）。
//!
//! 直接讀各 worktree 在共用 gitdir 裡的檔，不用 git2 開它們：資料夾讀不到（權限、外接碟沒接）時照樣看得出來

use crate::error::{KiraError, Result};
use git2::Repository;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

/// `refname` 是不是主工作目錄或別的 linked worktree 正在用的分支。自己就在這個分支上的不算；讀不到的當作在用
pub(crate) fn branch_in_use_elsewhere(repo: &Repository, refname: &str) -> Result<bool> {
    let head = repo.find_reference("HEAD")?;
    if head.symbolic_target() == Some(refname) {
        return Ok(false);
    }

    // linked worktree 的 gitdir 是共用 gitdir 底下的 `worktrees/<名稱>`，`commondir` 記著怎麼走回去
    let own = repo.path();
    let mut others = Vec::new();
    let common = if repo.is_worktree() {
        let up = fs::read_to_string(own.join("commondir"));
        let common = own.join(line(&up.map_err(|_| KiraError::PermissionDenied)?));
        // bare repo 沒有工作目錄，它的 HEAD 不算在用
        if !Repository::open(&common)?.is_bare() {
            others.push(common.clone());
        }
        common
    } else {
        own.to_path_buf()
    };
    match fs::read_dir(common.join("worktrees")) {
        Ok(entries) => {
            for entry in entries {
                let entry = entry.map_err(|_| KiraError::PermissionDenied)?;
                // 每個 worktree 是一個資料夾；Finder 打開過這裡會留下 `.DS_Store`
                let is_file = entry.file_type().is_ok_and(|kind| !kind.is_dir());
                let is_own = repo.is_worktree() && own.file_name() == Some(&entry.file_name());
                if !is_file && !is_own && !folder_is_gone(&entry.path()) {
                    others.push(entry.path());
                }
            }
        }
        Err(e) if e.kind() == ErrorKind::NotFound => {}
        Err(_) => return Err(KiraError::PermissionDenied),
    }

    let is_it = |name: &str| same_branch(repo, &common, name, refname);
    Ok(others.iter().any(|gitdir| uses(gitdir, is_it)))
}

/// 去掉行尾。不用 `trim_end`：它連全形空白也去掉，分支名可以用那個字結尾（ASCII 的空白不行）
fn line(text: &str) -> &str {
    text.trim_end_matches(|c: char| c.is_ascii_whitespace())
}

/// worktree 的資料夾已經刪掉、只剩 `git worktree prune` 會清的紀錄（git 自己還是會擋，這裡放行：沒有工作目錄會
/// 對不上）。`git worktree lock` 過的是暫時不在，例如放在外接碟，不算
fn folder_is_gone(gitdir: &Path) -> bool {
    let Ok(dot_git) = fs::read_to_string(gitdir.join("gitdir")) else {
        return false;
    };
    let found = fs::symlink_metadata(gitdir.join(line(&dot_git)));
    found.is_err_and(|e| e.kind() == ErrorKind::NotFound) && !gitdir.join("locked").exists()
}

/// 這個 worktree 停在 `is_it` 的分支上，或在它上面 rebase / bisect 到一半
fn uses(gitdir: &Path, is_it: impl Fn(&str) -> bool) -> bool {
    // 分支名可以不是 UTF-8；那種名稱對不到任何要切的分支，不能當成讀不到
    let read = |file: &str| match fs::read(gitdir.join(file)) {
        Ok(text) => Ok(Some(line(&String::from_utf8_lossy(&text)).to_string())),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    };
    let head = match read("HEAD") {
        Ok(head) => head.unwrap_or_default(),
        Err(_) => return true,
    };
    if let Some(name) = head.strip_prefix("ref: ") {
        // 停在別的分支上就不看下面那些檔：bisect 沒有收尾就切走，`BISECT_START` 會一直留著
        return is_it(name);
    }
    let files = [
        "rebase-merge/head-name",
        "rebase-apply/head-name",
        "BISECT_START",
    ];
    files.iter().any(|file| match read(file) {
        // BISECT_START 只寫短名，也可能是 commit，那就對不到任何分支
        Ok(Some(name)) if name.starts_with("refs/") => is_it(&name),
        Ok(Some(name)) => is_it(&format!("refs/heads/{name}")),
        Ok(None) => false,
        Err(_) => true,
    })
}

/// 兩個名稱是不是同一個分支：同名、`name` 是指過去的 symbolic ref，或磁碟不分大小寫時只差大小寫
/// （`git worktree add ../wt FEAT` 用的就是 `feat`）
fn same_branch(repo: &Repository, common: &Path, name: &str, refname: &str) -> bool {
    let resolved = || repo.find_reference(name)?.resolve();
    let on_disk = |name: &str| -> Option<PathBuf> { fs::canonicalize(common.join(name)).ok() };
    name == refname
        || resolved().is_ok_and(|r| r.name() == Some(refname))
        || on_disk(name).is_some_and(|path| on_disk(refname) == Some(path))
}

#[cfg(test)]
mod tests {
    use super::*;
    use git2::{Signature, WorktreeAddOptions};
    use tempfile::TempDir;

    const FEATURE: &str = "refs/heads/feature";

    /// 主工作目錄在 main；linked worktree 在 `feature`。回傳它在共用 gitdir 裡的資料夾與它的工作目錄
    fn with_linked(bare: bool) -> (TempDir, Repository, PathBuf, PathBuf) {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("main");
        let repo = if bare {
            Repository::init_bare(path).unwrap()
        } else {
            Repository::init(path).unwrap()
        };
        let sig = Signature::now("t", "t@example.com").unwrap();
        let tree = repo.treebuilder(None).unwrap().write().unwrap();
        let tree = repo.find_tree(tree).unwrap();
        for name in ["refs/heads/main", FEATURE] {
            repo.commit(Some(name), &sig, &sig, "c", &tree, &[])
                .unwrap();
        }
        repo.set_head("refs/heads/main").unwrap();
        let folder = dir.path().join("linked");
        let feature = repo.find_reference(FEATURE).unwrap();
        let mut opts = WorktreeAddOptions::new();
        opts.reference(Some(&feature));
        repo.worktree("linked", &folder, Some(&opts)).unwrap();
        drop((tree, feature));
        let gitdir = repo.path().join("worktrees/linked");
        (dir, repo, gitdir, folder)
    }

    /// linked worktree 的 HEAD 改成 detached
    fn detach(repo: &Repository, gitdir: &Path) {
        let tip = repo.refname_to_id(FEATURE).unwrap();
        fs::write(gitdir.join("HEAD"), format!("{tip}\n")).unwrap();
    }

    #[test]
    fn both_directions_count_but_the_own_branch_does_not() {
        let (_dir, repo, _gitdir, folder) = with_linked(false);
        let linked = Repository::open(folder).unwrap();
        assert!(branch_in_use_elsewhere(&repo, FEATURE).unwrap());
        assert!(branch_in_use_elsewhere(&linked, "refs/heads/main").unwrap());
        assert!(!branch_in_use_elsewhere(&repo, "refs/heads/main").unwrap());
        assert!(!branch_in_use_elsewhere(&linked, FEATURE).unwrap());

        // 兩邊已經停在同一個分支上（`git switch --ignore-other-worktrees`）：留在原地不算切過去
        repo.reference_symbolic("HEAD", FEATURE, true, "").unwrap();
        assert!(!branch_in_use_elsewhere(&repo, FEATURE).unwrap());
    }

    // 自己做到一半的 bisect 不是「別的 worktree」
    #[test]
    fn the_own_bisect_does_not_count() {
        let (_dir, repo, gitdir, folder) = with_linked(false);
        detach(&repo, &gitdir);
        fs::write(gitdir.join("BISECT_START"), "feature\n").unwrap();
        let linked = Repository::open(folder).unwrap();
        assert!(!branch_in_use_elsewhere(&linked, FEATURE).unwrap());
        assert!(branch_in_use_elsewhere(&repo, FEATURE).unwrap());
    }

    // rebase 與 bisect 期間 HEAD 是 detached，做完會回到原本的分支
    #[test]
    fn a_worktree_in_the_middle_of_a_rebase_or_bisect_still_uses_its_branch() {
        let (_dir, repo, gitdir, _folder) = with_linked(false);
        detach(&repo, &gitdir);
        assert!(!branch_in_use_elsewhere(&repo, FEATURE).unwrap());
        for (file, text) in [
            ("rebase-merge/head-name", "refs/heads/feature\n"),
            ("rebase-apply/head-name", "refs/heads/feature\n"),
            ("BISECT_START", "feature\n"),
        ] {
            let file = gitdir.join(file);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(&file, text).unwrap();
            assert!(branch_in_use_elsewhere(&repo, FEATURE).unwrap(), "{file:?}");
            // 沒有收尾就切到別的分支：檔還留著，但已經沒在用
            fs::write(gitdir.join("HEAD"), "ref: refs/heads/other\n").unwrap();
            assert!(!branch_in_use_elsewhere(&repo, FEATURE).unwrap());
            detach(&repo, &gitdir);
            fs::remove_file(&file).unwrap();
            assert!(!branch_in_use_elsewhere(&repo, FEATURE).unwrap());
        }
    }

    // 資料夾刪掉的不算；`git worktree lock` 過的只是暫時不在
    #[test]
    fn a_deleted_worktree_does_not_count_unless_it_is_locked() {
        let (_dir, repo, gitdir, folder) = with_linked(false);
        fs::remove_dir_all(folder).unwrap();
        assert!(!branch_in_use_elsewhere(&repo, FEATURE).unwrap());
        fs::write(gitdir.join("locked"), "").unwrap();
        assert!(branch_in_use_elsewhere(&repo, FEATURE).unwrap());
    }

    // 從別處複製來的名稱尾端可能帶全形空白，那是另一個分支
    #[test]
    fn a_name_that_ends_with_a_wide_space_is_its_own_branch() {
        let (_dir, repo, gitdir, _folder) = with_linked(false);
        let wide = format!("{FEATURE}\u{3000}");
        let tip = repo.refname_to_id(FEATURE).unwrap();
        repo.reference(&wide, tip, false, "").unwrap();
        fs::create_dir_all(gitdir.join("rebase-merge")).unwrap();
        for (file, text) in [
            ("HEAD", format!("ref: {wide}\n")),
            ("rebase-merge/head-name", format!("{wide}\n")),
            ("BISECT_START", "feature\u{3000}\n".to_string()),
        ] {
            detach(&repo, &gitdir);
            fs::write(gitdir.join(file), text).unwrap();
            assert!(branch_in_use_elsewhere(&repo, &wide).unwrap(), "{file}");
            assert!(!branch_in_use_elsewhere(&repo, FEATURE).unwrap(), "{file}");
            fs::remove_file(gitdir.join(file)).unwrap();
        }
    }

    // 不是 worktree 紀錄的東西不能讓每個分支都切不了
    #[test]
    fn a_stray_file_or_an_odd_branch_name_blocks_nothing() {
        let (_dir, repo, gitdir, _folder) = with_linked(false);
        fs::write(gitdir.with_file_name(".DS_Store"), "x").unwrap();
        fs::write(gitdir.join("HEAD"), b"ref: refs/heads/caf\xe9\n").unwrap();
        assert!(!branch_in_use_elsewhere(&repo, FEATURE).unwrap());
    }

    #[test]
    fn a_bare_main_repo_uses_no_branch() {
        let (_dir, _repo, _gitdir, folder) = with_linked(true);
        let linked = Repository::open(folder).unwrap();
        assert!(!branch_in_use_elsewhere(&linked, "refs/heads/main").unwrap());
    }

    #[test]
    fn another_name_for_the_same_branch_counts() {
        let (_dir, repo, gitdir, _folder) = with_linked(false);
        repo.reference_symbolic("refs/heads/alias", FEATURE, false, "")
            .unwrap();
        fs::write(gitdir.join("HEAD"), "ref: refs/heads/alias\n").unwrap();
        assert!(branch_in_use_elsewhere(&repo, FEATURE).unwrap());

        // 分大小寫的檔案系統上，FEATURE 是另一個（不存在的）分支
        let same_file = repo.path().join("refs/heads/FEATURE").exists();
        fs::write(gitdir.join("HEAD"), "ref: refs/heads/FEATURE\n").unwrap();
        assert_eq!(branch_in_use_elsewhere(&repo, FEATURE).unwrap(), same_file);
    }

    #[cfg(unix)]
    #[test]
    fn a_worktree_that_cannot_be_read_counts() {
        use std::os::unix::fs::PermissionsExt;
        let (_dir, repo, gitdir, folder) = with_linked(false);
        let allow = |path: &Path, mode| {
            fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
        };
        allow(&folder, 0);
        let folder_locked = branch_in_use_elsewhere(&repo, FEATURE).unwrap();
        allow(&folder, 0o755);
        assert!(folder_locked);

        allow(&gitdir.join("HEAD"), 0);
        let head_locked = branch_in_use_elsewhere(&repo, FEATURE).unwrap();
        allow(&gitdir.join("HEAD"), 0o644);
        assert!(head_locked);
    }
}
