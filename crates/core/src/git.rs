//! The few git operations the app needs, for folders on any computer. All blocking.

mod here;

use crate::calls::calls;
use crate::diff::Part;
use crate::undo::{Put, Undo};
use anyhow::Result;
#[cfg(test)]
pub(crate) use here::tests;
pub use here::{Fork, Joined, Look, Removed, Seen, Worktree};
// Only for folders on this computer.
pub use here::{clone, drop_fork, fork, guard, is_changed, join, left_out, programs_in, rescue};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

calls! { here:
    fn root(dir: &Path) -> Option<PathBuf>;

    /// Where the repository of a folder keeps its commits, also for a worktree.
    fn store(dir: &Path) -> Option<PathBuf>;

    fn head(dir: &Path) -> Option<String>;

    fn branch(dir: &Path) -> Option<String>;

    /// All folders the repository is checked out in, the main one first. The copies that
    /// subagents work in for a while are left out.
    fn checkouts(dir: &Path) -> Result<Vec<Worktree>>;

    /// Creates `<parent>/<repo>-<name>` on a new branch `debil/<name>` from HEAD.
    fn create_worktree(repo: &Path, parent: &Path, name: &str) -> Result<Worktree>;

    /// Everything that differs from `base` (HEAD when `None`), including untracked files.
    /// Works on a scratch index, so the user's staging area is untouched.
    fn changes(dir: &Path, base: Option<&str>) -> Result<String>;

    /// The same with all unchanged lines of the changed files, unless that is more than `max`.
    /// Without `spaces`, lines that differ only in white space count as unchanged.
    fn look(dir: &Path, base: Option<&str>, max: usize, spaces: bool) -> Result<Look>;

    /// The names of all files that differ between these pairs of trees.
    fn changed_in(dir: &Path, turns: &[(String, Option<String>)]) -> Result<BTreeSet<String>>;

    /// What is staged, as a tree that files can be put back to.
    fn index_tree(dir: &Path) -> Result<String>;

    /// What is staged, or what is not. `tree` is that of the files or of the index.
    fn look_staging(dir: &Path, staged: bool, max: usize, spaces: bool) -> Result<Look>;

    /// Files with something staged, and whether that is all that changed in them.
    fn staged(dir: &Path) -> Result<Vec<(String, bool)>>;

    /// Puts files into the index as they are now, or takes their changes out of it.
    fn stage(dir: &Path, paths: &[String], on: bool) -> Result<()>;

    /// Puts one part of a change into the index, or takes it out.
    fn stage_part(dir: &Path, part: &Part, on: bool) -> Result<()>;

    /// Commits what is staged and nothing else.
    fn commit_staged(dir: &Path, message: &str) -> Result<String>;

    /// All files as they are now, as a tree object. Ignored files are not in it. It is kept for
    /// `owner` until `forget`, since git deletes after a while what nothing points at.
    fn snapshot(dir: &Path, owner: &str) -> Result<String>;

    /// Puts trees into the one tree that a session's ref points at. A ref to a tree does not
    /// show up among the commits in `git log --all`.
    fn keep(dir: &Path, owner: &str, trees: &[String]) -> Result<()>;

    /// Keeps for one session what is kept for another one.
    fn share(dir: &Path, from: &str, to: &str) -> Result<()>;

    /// Lets git clean up the snapshots of a session that is gone.
    fn forget(dir: &Path, owner: &str) -> Result<()>;

    /// Puts files back to how they are in `tree` (HEAD when `None`): `paths`, relative to the
    /// repository, or everything in `dir`. Files the tree does not have are deleted. All of
    /// them can be brought back with `undo`. The person's staging area is not touched.
    fn restore(dir: &Path, tree: Option<&str>, paths: Option<&[String]>) -> Result<Put>;

    /// Takes an agent's changes to `paths` back: they become what they are in `base`, with
    /// what others did to them. `others` are the times when the agent was not at work, as trees
    /// before and after, the last one until now. Where both changed the same lines, the lines
    /// of `base` are taken.
    fn reject(
        dir: &Path,
        base: Option<&str>,
        others: &[(String, Option<String>)],
        paths: &[String],
    ) -> Result<Put>;

    /// Brings back what `restore`, `reject` or `undo_part` took away. What is there now goes to
    /// a safe place as well, so this can be undone in turn.
    fn undo(dir: &Path, what: &Undo) -> Result<Put>;

    /// Takes one part of a change back in the files, leaving everything else. Fails without
    /// touching the file if those lines are not there any more.
    fn undo_part(dir: &Path, part: &Part) -> Result<Put>;

    /// The tree (HEAD when `None`) with one part of a change added to it.
    fn take_part(dir: &Path, tree: Option<&str>, part: &Part) -> Result<String>;

    /// The tree with some files as they are in the tree `from`.
    fn take_files(
        dir: &Path,
        tree: Option<&str>,
        from: &str,
        paths: &[String],
    ) -> Result<String>;

    /// Which of some files are not any more what they are in a tree.
    fn differ(dir: &Path, tree: &str, paths: &[String]) -> Result<Vec<String>>;

    /// Subjects of the latest commits.
    fn recent_subjects(dir: &Path) -> String;

    /// The latest commits with their subjects.
    fn recent_commits(dir: &Path) -> Vec<(String, String)>;

    /// Files with uncommitted changes, including untracked ones.
    fn dirty_files(dir: &Path) -> Result<usize>;

    /// Files that are not as they were `before`, or not committed: 1 for a new one, 2 for a changed
    /// one, 3 for a deleted one. The other value is for the next time.
    fn touched(
        dir: &Path,
        before: &Seen,
    ) -> (Vec<(PathBuf, u8)>, Seen), or |_| (vec![], before.clone());

    /// Commits everything on the branch of a worktree that is about to go, hooks aside, so
    /// that nothing is lost. Does nothing if there is nothing to commit.
    fn shelve(dir: &Path, message: &str) -> Result<()>;

    /// Makes the changes since `base` in one checkout also in another one, all or none. The
    /// result is not committed. Gives the number of files.
    fn bring(from: &Path, base: &str, into: &Path) -> Result<usize>;

    /// Whether a branch has this commit.
    fn contains(dir: &Path, branch: &str, commit: &str) -> bool;

    /// Whether the branch was made here for a pull request of somebody else's copy.
    fn is_fetched(dir: &Path, branch: &str) -> bool;

    /// Removes a worktree. Git refuses if it holds uncommitted work; the branch stays. Files
    /// that git ignores are in no commit, so they are copied first.
    fn remove_worktree(repo: &Path, path: &Path) -> Result<Removed>;

    /// Takes back a worktree that nothing was done in, with its branch.
    fn drop_worktree(repo: &Path, tree: &Worktree) -> Result<()>;

    /// Commits all changes, or only those of some files, whatever else is staged.
    fn commit(dir: &Path, message: &str, paths: Option<&[String]>) -> Result<String>;

    /// Remote repositories, `origin` first.
    fn remotes(dir: &Path) -> Vec<String>;

    /// Where a remote is, as it is written in the settings of the repository or of the person.
    fn remote_url(dir: &Path, remote: &str) -> Option<String>;

    /// Switches to a branch of a remote. `from` is where its commits are, and `branch` how it is
    /// called here.
    fn switch_to_fetched(dir: &Path, remote: &str, from: &str, branch: &str) -> Result<()>;

    /// The main branch of a remote, as far as git knows it.
    fn remote_head(dir: &Path, remote: &str) -> Option<String>;

    fn new_branch(dir: &Path, name: &str) -> Result<()>;

    fn push(dir: &Path, remote: &str, branch: &str) -> Result<()>;

    /// Sends the commits of the current branch to where it already is on the server.
    fn push_on(dir: &Path) -> Result<()>;

    /// How many commits are here that another one does not have. Nothing if git does not know it.
    fn since(dir: &Path, commit: &str) -> Option<usize>;

    /// Commits that are here and not in the main branch, and what they change.
    fn ahead(dir: &Path, base: &str) -> Result<(String, String)>;
}

/// Linked worktrees of the repository, without the main one.
pub fn worktrees(dir: &Path) -> Result<Vec<Worktree>> {
    Ok(checkouts(dir)?.into_iter().skip(1).collect())
}

pub fn commit_all(dir: &Path, message: &str) -> Result<String> {
    commit(dir, message, None)
}

/// Leaves only the files in a diff that changed while the agent was at work. Without its turns,
/// or if they cannot be read any more, all of them stay.
pub fn only_own(dir: &Path, text: String, turns: Option<&[(String, Option<String>)]>) -> String {
    let (Some(turns), false) = (turns, text.is_empty()) else {
        return text;
    };
    let Ok(own) = changed_in(dir, turns) else {
        return text;
    };
    // Git puts names with signs of their own in quotes.
    let stays = |path: &str| own.contains(path) || path.contains('\\');
    (crate::diff::split_files(&text).into_iter())
        .filter(|(path, _)| stays(path))
        .map(|(_, text)| text)
        .collect()
}
