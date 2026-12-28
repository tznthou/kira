//! checkout 之前的檢查（切分支與 pull 共用）：不讓 checkout 蓋掉或刪掉「沒進版控的本機檔」（未追蹤，或被
//! 忽略的，例如 `.env`）。這種檔 git 沒有備份，沒了就救不回來。
//!
//! 不能只靠 libgit2 的旗標：`overwrite_ignored(false)` 只擋「同一個路徑上被忽略的檔或資料夾」。資料夾本身沒被
//! 忽略、裡面只有被忽略的檔時，它當成空資料夾刪掉；移除 submodule 時整個資料夾刪掉；force 時擋在路上的檔、
//! symlink 與資料夾一律先刪再寫，上層是 symlink 時還會刪到它指向的資料夾裡。
//!
//! 所以這裡照 checkout 會動到的路徑逐一問檔案系統，不列舉工作目錄（`node_modules`、`target` 可能有幾十萬個檔）

use crate::error::{KiraError, Result};
use git2::{Delta, DiffOptions, FileMode, Index, IndexEntry, Repository, StatusOptions, Tree};
use std::cell::OnceCell;
use std::collections::HashSet;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

const GITLINK: u32 = 0o160000;

/// checkout 到 `target` 會蓋掉或刪掉沒進版控的本機檔，就回 `CheckoutConflict`，什麼都不動。
///
/// 非 force：呼叫端已確認追蹤中的檔沒有改動，所以只看 `target` 與 index 不同的路徑（要寫的與要刪的）。
/// force：libgit2 也會還原沒變的路徑、刪掉 HEAD 有而 index 已經拿掉的（`git rm --cached`），全部都看
pub(crate) fn refuse_losing_local_files(
    repo: &Repository,
    target: &Tree,
    force: bool,
) -> Result<()> {
    let index = repo.index()?;
    let mut check = Check::new(repo.workdir().ok_or(KiraError::RepoNotOpen)?, &index);

    let mut opts = DiffOptions::new();
    opts.include_unmodified(force);
    let diff = repo.diff_tree_to_index(Some(target), Some(&index), Some(&mut opts))?;
    for delta in diff.deltas() {
        // 舊側是 target，新側是 index；只有一側有檔時，兩側的路徑仍然相同
        let (after, before) = (delta.old_file(), delta.new_file());
        let path = after.path().or(before.path());
        let to_submodule = after.mode() == FileMode::Commit;
        check.path(path.ok_or(KiraError::CheckoutConflict)?, to_submodule)?;
    }

    if force {
        if let Ok(head) = repo.head().and_then(|h| h.peel_to_tree()) {
            let diff = repo.diff_tree_to_index(Some(&head), Some(&index), None)?;
            for delta in diff.deltas().filter(|d| d.status() == Delta::Deleted) {
                let path = delta.old_file().path();
                check.path(path.ok_or(KiraError::CheckoutConflict)?, false)?;
            }
        }
    }
    Ok(())
}

struct Check<'a> {
    workdir: &'a Path,
    index: &'a Index,
    /// 確定是一般資料夾的上層：同一個資料夾底下的檔不用每次重查
    dirs: HashSet<PathBuf>,
    /// 會整個消失、裡面沒有本機檔的 submodule
    going: HashSet<PathBuf>,
    tracked_ids: OnceCell<HashSet<FileId>>,
}

impl<'a> Check<'a> {
    fn new(workdir: &'a Path, index: &'a Index) -> Self {
        Check {
            workdir,
            index,
            dirs: HashSet::new(),
            going: HashSet::new(),
            tracked_ids: OnceCell::new(),
        }
    }

    /// checkout 會在 `rel` 寫檔、刪檔或建 submodule 的資料夾（`to_submodule`：目標在這裡是 submodule）：
    /// 上層與這個位置上有沒有會被弄丟的檔
    fn path(&mut self, rel: &Path, to_submodule: bool) -> Result<()> {
        // 上層由外往內。最後一個是空路徑（工作目錄本身），不看
        let mut above: Vec<&Path> = rel.ancestors().skip(1).collect();
        above.pop();
        for dir in above.into_iter().rev() {
            if self.dirs.contains(dir) {
                continue;
            }
            match local_kind(&self.workdir.join(dir))? {
                LocalKind::Missing => return Ok(()),
                // 追蹤中的檔換成資料夾是目標自己的改動
                LocalKind::File if self.is_tracked(dir) => return Ok(()),
                LocalKind::File => return Err(KiraError::CheckoutConflict),
                // submodule 換成一般的資料夾
                LocalKind::Dir if self.is_submodule(dir) => return self.submodule_goes(dir),
                LocalKind::Dir => {
                    self.dirs.insert(dir.to_path_buf());
                }
            }
        }

        let full = self.workdir.join(rel);
        match local_kind(&full)? {
            LocalKind::Missing => Ok(()),
            LocalKind::File if self.is_tracked(rel) => Ok(()),
            LocalKind::File => Err(KiraError::CheckoutConflict),
            // 兩邊都是 submodule：checkout 不碰它裡面
            LocalKind::Dir if self.is_submodule(rel) && to_submodule => Ok(()),
            LocalKind::Dir if self.is_submodule(rel) => self.submodule_goes(rel),
            // git CLI 切走時會把 submodule 的資料夾留在原地，切回來時它就在這裡
            LocalKind::Dir if to_submodule && nothing_local_in_submodule(&full) => Ok(()),
            LocalKind::Dir if self.holds_untracked_file(rel) => Err(KiraError::CheckoutConflict),
            LocalKind::Dir => Ok(()),
        }
    }

    /// `rel` 上的檔是不是追蹤中的。名稱對不上時再比是不是同一個檔：不分大小寫、不分 Unicode 組合形式的磁碟上，
    /// 名稱不同也可能是它（index 只認得 ASCII 的大小寫）。硬連結也是同一個檔、卻是另一個路徑，不算（見 `file_id`）
    fn is_tracked(&self, rel: &Path) -> bool {
        self.entry(rel).is_some_and(|e| e.mode != GITLINK)
            || file_id(&self.workdir.join(rel)).is_some_and(|id| {
                self.tracked_ids
                    .get_or_init(|| {
                        let entries = self.index.iter().filter(|e| e.mode != GITLINK);
                        entries
                            .filter_map(|e| file_id(&self.workdir.join(entry_path(&e)?)))
                            .collect()
                    })
                    .contains(&id)
            })
    }

    fn is_submodule(&self, rel: &Path) -> bool {
        self.entry(rel).is_some_and(|e| e.mode == GITLINK)
    }

    /// 有衝突的檔沒有 stage 0，其他 stage 也算追蹤中
    fn entry(&self, rel: &Path) -> Option<IndexEntry> {
        (0..=3).find_map(|stage| self.index.get_path(rel, stage))
    }

    /// 資料夾裡（含子資料夾）有沒有沒在追蹤的檔，socket 之類也算；空資料夾不算，讀不到的當作有
    fn holds_untracked_file(&self, rel: &Path) -> bool {
        let Ok(entries) = fs::read_dir(self.workdir.join(rel)) else {
            return true;
        };
        entries.into_iter().any(|entry| {
            let Ok(entry) = entry else { return true };
            let rel = rel.join(entry.file_name());
            match entry.file_type() {
                // 查整個 submodule 時最上層的 `.git`，呼叫端看過了
                Ok(kind) if kind.is_file() && rel == Path::new(".git") => false,
                Ok(kind) if kind.is_dir() && self.is_submodule(&rel) => {
                    !nothing_local_in_submodule(&self.workdir.join(&rel))
                }
                Ok(kind) if kind.is_dir() => self.holds_untracked_file(&rel),
                Ok(_) => !self.is_tracked(&rel),
                Err(_) => true,
            }
        })
    }

    /// submodule 的資料夾會整個被刪（git CLI 會留著，libgit2 不會）：裡面沒有本機檔才放行
    fn submodule_goes(&mut self, rel: &Path) -> Result<()> {
        if !self.going.contains(rel) {
            if !nothing_local_in_submodule(&self.workdir.join(rel)) {
                return Err(KiraError::CheckoutConflict);
            }
            self.going.insert(rel.to_path_buf());
        }
        Ok(())
    }
}

/// 不存在、裡面沒有檔，或沒有任何改動、未追蹤與被忽略的檔，而且 commit 不在這個資料夾裡（`.git` 是檔案，內容在
/// 上層 repo 的 `.git/modules`）。沒追蹤的檔自己列，不問 status：它不報 socket，卻會報空資料夾
fn nothing_local_in_submodule(dir: &Path) -> bool {
    if matches!(local_kind(dir), Ok(LocalKind::Missing)) {
        return true;
    }
    let dot_git = local_kind(&dir.join(".git"));
    let clean = || -> std::result::Result<bool, git2::Error> {
        match dot_git {
            Ok(LocalKind::File) => {}
            // 還沒 init 的：裡面有任何檔都是本機的
            Ok(LocalKind::Missing) => {
                return Ok(!Check::new(dir, &Index::new()?).holds_untracked_file(Path::new("")))
            }
            _ => return Ok(false),
        }
        let repo = Repository::open(dir)?;
        let mut opts = StatusOptions::new();
        opts.include_untracked(false);
        let unchanged = repo.statuses(Some(&mut opts))?.is_empty();
        let index = repo.index()?;
        Ok(unchanged && !Check::new(dir, &index).holds_untracked_file(Path::new("")))
    };
    clean().unwrap_or(false)
}

enum LocalKind {
    Missing,
    /// symlink 也算，不跟過去
    File,
    Dir,
}

/// 看不出是什麼（沒有權限之類）就當作擋著
fn local_kind(path: &Path) -> Result<LocalKind> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() => Ok(LocalKind::Dir),
        Ok(_) => Ok(LocalKind::File),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(LocalKind::Missing),
        Err(_) => Err(KiraError::CheckoutConflict),
    }
}

/// （裝置, inode）
type FileId = (u64, u64);

/// 有硬連結的檔不給：另一個路徑也指到它，分不出是同一個路徑的另一種寫法、還是使用者自己連過去的
#[cfg(unix)]
fn file_id(path: &Path) -> Option<FileId> {
    use std::os::unix::fs::MetadataExt;
    let meta = fs::symlink_metadata(path).ok()?;
    (!meta.is_dir() && meta.nlink() == 1).then(|| (meta.dev(), meta.ino()))
}

/// Windows 只比名稱：對不上就當作沒在追蹤，寧可多擋
#[cfg(not(unix))]
fn file_id(_path: &Path) -> Option<FileId> {
    None
}

#[cfg(unix)]
fn entry_path(entry: &IndexEntry) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStrExt;
    Some(std::ffi::OsStr::from_bytes(&entry.path).into())
}

#[cfg(not(unix))]
fn entry_path(entry: &IndexEntry) -> Option<PathBuf> {
    std::str::from_utf8(&entry.path).ok().map(PathBuf::from)
}

// 檔對檔、檔對資料夾這些基本形狀在 branch.rs 與 remote.rs 的測試；這裡是 checkout 還原、刪除與 submodule 的部分
#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::branch::checkout_branch;
    use git2::{build::CheckoutBuilder, IndexTime, Oid, Signature};
    use tempfile::TempDir;

    /// 一個分支的內容：（路徑, 內容）；內容是 None 時那個路徑是 submodule
    type Files<'a> = &'a [(&'a str, Option<&'a str>)];

    fn entry(path: &str, mode: u32, id: Oid) -> IndexEntry {
        let zero = IndexTime::new(0, 0);
        IndexEntry {
            ctime: zero,
            mtime: zero,
            dev: 0,
            ino: 0,
            mode,
            uid: 0,
            gid: 0,
            file_size: 0,
            id,
            flags: 0,
            flags_extended: 0,
            path: path.as_bytes().to_vec(),
        }
    }

    fn commit(repo: &Repository, refname: &str, files: Files) -> Oid {
        let mut index = Index::new().unwrap();
        for (path, content) in files {
            let (mode, id) = match content {
                Some(text) => (0o100644, repo.blob(text.as_bytes()).unwrap()),
                None => (GITLINK, Oid::from_bytes(&[1; 20]).unwrap()),
            };
            index.add(&entry(path, mode, id)).unwrap();
        }
        let tree = repo.find_tree(index.write_tree_to(repo).unwrap()).unwrap();
        let sig = Signature::now("t", "t@example.com").unwrap();
        repo.commit(Some(refname), &sig, &sig, "c", &tree, &[])
            .unwrap()
    }

    /// 停在 main、工作目錄乾淨；`ignore` 寫進 info/exclude，不佔任何一邊的檔
    fn repo_with(main: Files, feature: Files, ignore: &str) -> (TempDir, Repository) {
        let dir = TempDir::new().unwrap();
        let repo = Repository::init(dir.path()).unwrap();
        commit(&repo, "refs/heads/main", main);
        commit(&repo, "refs/heads/feature", feature);
        repo.set_head("refs/heads/main").unwrap();
        repo.checkout_head(Some(CheckoutBuilder::new().force()))
            .unwrap();
        fs::write(repo.path().join("info/exclude"), ignore).unwrap();
        (dir, repo)
    }

    fn put(dir: &TempDir, path: &str) {
        let full = dir.path().join(path);
        fs::create_dir_all(full.parent().unwrap()).unwrap();
        fs::write(full, "mine").unwrap();
    }

    fn assert_refused(dir: &TempDir, repo: &Repository, mine: &str, force: bool, name: &str) {
        let result = checkout_branch(repo, "feature", force);
        let kept = fs::read_to_string(dir.path().join(mine)).ok();
        assert_eq!(kept.as_deref(), Some("mine"), "{name}, force={force}");
        assert!(
            matches!(result, Err(KiraError::CheckoutConflict)),
            "{name}, force={force}: {result:?}"
        );
        assert_eq!(repo.head().unwrap().shorthand(), Some("main"), "{name}");
    }

    // force 會還原每個追蹤中的路徑，兩個分支一樣的也會：本機把它換成自己的檔或資料夾時不能蓋
    #[test]
    fn force_keeps_what_took_the_place_of_a_tracked_path() {
        let same: Files = &[("d/a", Some("x")), ("f", Some("x"))];
        let changed: Files = &[("d/a", Some("y")), ("f/new", Some("y"))];
        for feature in [same, changed] {
            for ignore in ["", "d\nkey\n"] {
                let (dir, repo) = repo_with(same, feature, ignore);
                fs::remove_dir_all(dir.path().join("d")).unwrap();
                put(&dir, "d");
                assert_refused(&dir, &repo, "d", true, "file in place of a dir");

                let (dir, repo) = repo_with(same, feature, ignore);
                fs::remove_file(dir.path().join("f")).unwrap();
                put(&dir, "f/key");
                assert_refused(&dir, &repo, "f/key", true, "dir in place of a file");
            }
        }
    }

    // 上層換成 symlink 時，照著路徑寫會寫到它指向的資料夾，可能在 repo 外面
    #[cfg(unix)]
    #[test]
    fn force_does_not_follow_a_symlink_that_took_the_place_of_a_dir() {
        for ignore in ["", "d\n"] {
            let files: Files = &[("d/a", Some("x"))];
            let (dir, repo) = repo_with(files, files, ignore);
            let outside = TempDir::new().unwrap();
            fs::write(outside.path().join("a"), "mine").unwrap();
            fs::remove_dir_all(dir.path().join("d")).unwrap();
            std::os::unix::fs::symlink(outside.path(), dir.path().join("d")).unwrap();
            assert_refused(&dir, &repo, "d/a", true, "symlink in place of a dir");
        }
    }

    // `git rm --cached` 之後留下的檔已經不在版控裡，目標有沒有它都一樣
    #[test]
    fn force_keeps_a_file_that_was_just_untracked() {
        let with: Files = &[("a", Some("x")), (".env", Some("x"))];
        let without: Files = &[("a", Some("y"))];
        for feature in [with, without] {
            let (dir, repo) = repo_with(with, feature, ".env\n");
            let mut index = repo.index().unwrap();
            index.remove_path(Path::new(".env")).unwrap();
            index.write().unwrap();
            put(&dir, ".env");
            assert_refused(&dir, &repo, ".env", true, "git rm --cached");
        }
    }

    #[test]
    fn a_new_submodule_does_not_replace_local_files() {
        let main: Files = &[("a", Some("x"))];
        for (sub, mine) in [("lib", "lib"), ("v/lib", "v"), ("lib", "lib/key")] {
            for ignore in ["", "lib\nv\nkey\n"] {
                for force in [false, true] {
                    let feature: Files = &[("a", Some("x")), (sub, None)];
                    let (dir, repo) = repo_with(main, feature, ignore);
                    put(&dir, mine);
                    assert_refused(&dir, &repo, mine, force, sub);
                }
            }
        }
    }

    // 移除 submodule、或把它換成一般的檔與資料夾：libgit2 會刪掉整個資料夾，空的才放行
    #[test]
    fn a_submodule_that_goes_away_does_not_take_local_files_with_it() {
        let main: Files = &[("a", Some("x")), ("lib", None)];
        let gone: Files = &[("a", Some("x"))];
        let dir_instead: Files = &[("a", Some("x")), ("lib/new", Some("y"))];
        for feature in [gone, dir_instead] {
            for force in [false, true] {
                let (dir, repo) = repo_with(main, feature, "");
                put(&dir, "lib/key");
                assert_refused(&dir, &repo, "lib/key", force, "submodule goes away");

                let (_dir, repo) = repo_with(main, feature, "");
                checkout_branch(&repo, "feature", force).unwrap();
            }
        }
    }

    // 真的 clone 下來的 submodule：乾淨的可以切走（內容還在 .git/modules），多了被忽略的檔就不行
    #[test]
    fn a_cloned_submodule_can_go_away_only_when_nothing_in_it_is_local() {
        let source = TempDir::new().unwrap();
        let sub = Repository::init(source.path()).unwrap();
        commit(
            &sub,
            "HEAD",
            &[("code", Some("x")), (".gitignore", Some("key\n"))],
        );
        for (mine, force) in [
            (None, false),
            (None, true),
            (Some("lib/key"), false),
            (Some("lib/key"), true),
        ] {
            let (dir, repo) = repo_with(&[("a", Some("x"))], &[("a", Some("x"))], "");
            add_submodule(&repo, source.path(), "lib");
            assert!(dir.path().join("lib/code").is_file());

            match mine {
                Some(mine) => {
                    put(&dir, mine);
                    assert_refused(&dir, &repo, mine, force, "cloned submodule");
                }
                None => {
                    checkout_branch(&repo, "feature", force).unwrap();
                }
            }
        }
    }

    /// 在 `repo` 的目前分支加一個真的 clone 下來的 submodule，commit
    fn add_submodule(repo: &Repository, source: &Path, path: &str) {
        let url = source.to_str().unwrap();
        let mut module = repo.submodule(url, Path::new(path), true).unwrap();
        module.clone(None).unwrap();
        module.add_finalize().unwrap();
        let tree = repo.index().unwrap().write_tree().unwrap();
        let tree = repo.find_tree(tree).unwrap();
        let sig = Signature::now("t", "t@example.com").unwrap();
        let parent = repo.head().unwrap().peel_to_commit().unwrap();
        repo.commit(Some("HEAD"), &sig, &sig, "sub", &tree, &[&parent])
            .unwrap();
    }

    // 連到追蹤中的檔的硬連結，路徑本身沒在追蹤：刪掉它，就地改過的內容也可能跟著不見
    #[cfg(unix)]
    #[test]
    fn a_hard_link_to_a_tracked_file_is_not_tracked() {
        let main: Files = &[("example", Some("x"))];
        for (theirs, mine) in [("my.key", "my.key"), ("d", "d/my.key")] {
            for force in [false, true] {
                let feature: Files = &[("example", Some("x")), (theirs, Some("y"))];
                let (dir, repo) = repo_with(main, feature, "*.key\n");
                let link = dir.path().join(mine);
                fs::create_dir_all(link.parent().unwrap()).unwrap();
                fs::hard_link(dir.path().join("example"), &link).unwrap();
                let result = checkout_branch(&repo, "feature", force);
                assert_eq!(fs::read_to_string(&link).unwrap(), "x", "{mine}");
                assert!(
                    matches!(result, Err(KiraError::CheckoutConflict)),
                    "{mine}, force={force}: {result:?}"
                );
            }
        }
    }

    // status 看不出來的兩種：空資料夾不是檔，不擋；socket 是，要擋
    #[cfg(unix)]
    #[test]
    fn a_submodule_is_checked_for_what_status_does_not_tell() {
        let files: Files = &[("code", Some("x"))];
        let (source, _source_repo) = repo_with(files, files, "");
        for force in [false, true] {
            let (dir, repo) = repo_with(&[("a", Some("x"))], &[("a", Some("x"))], "");
            add_submodule(&repo, source.path(), "lib");
            let socket = dir.path().join("lib/s");
            let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
            let result = checkout_branch(&repo, "feature", force);
            assert!(
                matches!(result, Err(KiraError::CheckoutConflict)),
                "force={force}: {result:?}"
            );
            drop(listener);
            fs::remove_file(&socket).unwrap();
            // 改過的追蹤檔：內容只在這個資料夾裡
            let code = dir.path().join("lib/code");
            let before = fs::read(&code).unwrap();
            fs::write(&code, "mine").unwrap();
            let result = checkout_branch(&repo, "feature", force);
            assert!(result.is_err(), "force={force}");
            assert_eq!(fs::read_to_string(&code).unwrap(), "mine");
            fs::write(&code, before).unwrap();
            fs::create_dir_all(dir.path().join("lib/cache/empty")).unwrap();
            checkout_branch(&repo, "feature", force).unwrap();
        }
    }

    // 還沒 init 的 submodule 只是普通資料夾：空的子資料夾不擋，有檔就擋
    #[test]
    fn a_submodule_that_was_never_set_up_is_checked_for_any_file() {
        let files: Files = &[("code", Some("x"))];
        let (source, _source_repo) = repo_with(files, files, "");
        for force in [false, true] {
            let (dir, repo) = repo_with(&[("a", Some("x"))], &[("a", Some("x"))], "");
            add_submodule(&repo, source.path(), "lib");
            let lib = dir.path().join("lib");
            fs::remove_dir_all(&lib).unwrap();
            fs::create_dir_all(lib.join("cache/empty")).unwrap();
            fs::write(lib.join("cache/mine"), "mine").unwrap();
            let result = checkout_branch(&repo, "feature", force);
            assert!(
                matches!(result, Err(KiraError::CheckoutConflict)),
                "force={force}: {result:?}"
            );
            fs::remove_file(lib.join("cache/mine")).unwrap();
            checkout_branch(&repo, "feature", force).unwrap();
        }
    }

    // submodule 裡面還有 submodule：乾淨的、沒初始化的都可以切走，內層有被忽略的檔就不行
    #[test]
    fn a_nested_submodule_is_checked_like_the_outer_one() {
        let ignore: Files = &[("code", Some("x")), (".gitignore", Some("key\n"))];
        let (inner, _inner_repo) = repo_with(ignore, ignore, "");
        let (outer, outer_repo) = repo_with(ignore, ignore, "");
        add_submodule(&outer_repo, inner.path(), "deep");
        for initialized in [false, true] {
            for mine in [None, Some("lib/deep/key")] {
                for force in [false, true] {
                    let name = format!("initialized={initialized}, mine={mine:?}, force={force}");
                    let (dir, repo) = repo_with(&[("a", Some("x"))], &[("a", Some("x"))], "");
                    add_submodule(&repo, outer.path(), "lib");
                    let lib = Repository::open(dir.path().join("lib")).unwrap();
                    let mut deep = lib.find_submodule("deep").unwrap();
                    if initialized {
                        deep.update(true, None).unwrap();
                        assert!(dir.path().join("lib/deep/code").is_file(), "{name}");
                    }
                    match mine {
                        Some(mine) => {
                            put(&dir, mine);
                            assert_refused(&dir, &repo, mine, force, &name);
                        }
                        None => {
                            checkout_branch(&repo, "feature", force).expect(&name);
                        }
                    }
                }
            }
        }
    }

    // git CLI 切走時把 submodule 的資料夾留在原地。強制切回去：乾淨的可以，裡面有本機檔就不行。
    // 一般切換由 libgit2 自己擋（資料夾不是空的）
    #[test]
    fn a_submodule_folder_left_behind_does_not_block_a_forced_switch_back() {
        let ignore: Files = &[("code", Some("x")), (".gitignore", Some("key\n"))];
        let (source, _source_repo) = repo_with(ignore, ignore, "");
        for mine in [None, Some("lib/key")] {
            let (dir, repo) = repo_with(&[("a", Some("x"))], &[("a", Some("x"))], "");
            add_submodule(&repo, source.path(), "lib");
            let with_lib = repo.head().unwrap().target().unwrap();
            repo.reference("refs/heads/feature", with_lib, true, "")
                .unwrap();
            // 主分支退回沒有 submodule 的 commit，資料夾不動
            let base = repo.find_commit(with_lib).unwrap().parent_id(0).unwrap();
            repo.reset(
                &repo.find_object(base, None).unwrap(),
                git2::ResetType::Mixed,
                None,
            )
            .unwrap();
            fs::remove_file(dir.path().join(".gitmodules")).unwrap();
            assert!(dir.path().join("lib/code").is_file());
            match mine {
                Some(mine) => {
                    put(&dir, mine);
                    assert_refused(&dir, &repo, mine, true, "left behind");
                }
                None => {
                    checkout_branch(&repo, "feature", true).unwrap();
                }
            }
        }
    }

    // 對照：submodule 兩邊都有時，裡面的本機檔不擋也不動
    #[test]
    fn a_submodule_that_stays_is_left_alone() {
        let main: Files = &[("a", Some("x")), ("lib", None)];
        let feature: Files = &[("a", Some("y")), ("lib", None)];
        for force in [false, true] {
            let (dir, repo) = repo_with(main, feature, "");
            put(&dir, "lib/key");
            checkout_branch(&repo, "feature", force).unwrap();
            let kept = fs::read_to_string(dir.path().join("lib/key")).unwrap();
            assert_eq!(kept, "mine", "force={force}");
        }
    }

    // 對照：追蹤中的檔名只差非 ASCII 的大小寫時，不分大小寫的磁碟上是同一個檔，不能當成本機檔擋下
    #[cfg(unix)]
    #[test]
    fn a_tracked_name_that_differs_only_in_non_ascii_case_is_not_local() {
        let (dir, repo) = repo_with(&[("É", Some("x"))], &[("é", Some("x"))], "");
        if !dir.path().join("é").exists() {
            return; // 分大小寫的檔案系統：兩個檔
        }
        checkout_branch(&repo, "feature", false).unwrap();
        assert!(dir.path().join("é").is_file());
    }

    // 對照：force 照樣丟掉追蹤中的改動、還原刪掉的檔
    #[test]
    fn force_still_discards_changes_to_tracked_files() {
        let (dir, repo) = repo_with(
            &[("a", Some("x")), ("d/b", Some("x")), ("gone", Some("x"))],
            &[("a", Some("x")), ("d/b", Some("y"))],
            "",
        );
        fs::write(dir.path().join("a"), "edited").unwrap();
        fs::remove_dir_all(dir.path().join("d")).unwrap();
        checkout_branch(&repo, "feature", true).unwrap();
        assert_eq!(fs::read_to_string(dir.path().join("a")).unwrap(), "x");
        assert_eq!(fs::read_to_string(dir.path().join("d/b")).unwrap(), "y");
        assert!(!dir.path().join("gone").exists());
    }
}
