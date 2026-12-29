//! The other side of the table in `pull`: this computer has what the service wants.

use super::*;

pub fn find(dir: &Path) -> Result<Option<Pull>> {
    // Without a name a server may answer with any pull request at all.
    let Some(branch) = git::branch(dir).filter(|branch| !branch.is_empty()) else {
        return Ok(None);
    };
    let Some(pull) = with(dir, |service| service.find(&branch))? else {
        return Ok(None);
    };
    Ok(Some(Pull {
        unpushed: git::since(dir, &pull.commit).unwrap_or_default(),
        ..pull
    }))
}

pub fn open(dir: &Path) -> Result<Vec<Brief>> {
    with(dir, |service| service.open())
}

pub fn log_of(dir: &Path, check: &Check) -> Result<String> {
    with(dir, |service| service.log_of(check))
}

pub fn default_branch(dir: &Path) -> Option<String> {
    let remote = git::remotes(dir).into_iter().next()?;
    if let Some(branch) = git::remote_head(dir, &remote) {
        return Some(branch);
    }
    with(dir, |service| Ok(service.default_branch())).ok()?
}

/// A branch that everybody works from. Nothing is pushed to it without a pull request.
fn is_main(dir: &Path, branch: &str) -> bool {
    match default_branch(dir) {
        Some(main) => main == branch,
        None => matches!(branch, "main" | "master" | "trunk"),
    }
}

pub fn create(dir: &Path, new: &New) -> Result<()> {
    ensure!(new.branch != new.base, "The branch cannot go into itself.");
    let now = git::branch(dir);
    if now != new.from {
        let now = match &now {
            Some(now) => format!("on the branch {now}"),
            None => "on no branch".into(),
        };
        bail!("The folder is {now} now. Look at the commits again.");
    }
    ensure!(
        !is_main(dir, &new.branch),
        "Nothing was pushed: {} is the main branch, and everybody would get the commits at once.",
        new.branch
    );
    if now.as_deref() != Some(new.branch.as_str()) {
        git::new_branch(dir, &new.branch)?;
    }
    let remotes = git::remotes(dir);
    let remote = remotes.first().context("This folder has no remote.")?;
    git::push(dir, remote, &new.branch)?;
    with(dir, |service| service.create(new))
}

pub fn merge(dir: &Path, number: u64, how: &str, commit: &str) -> Result<()> {
    with(dir, |service| service.merge(number, how, commit))
}

pub fn change(dir: &Path, number: u64, what: &str) -> Result<()> {
    with(dir, |service| match what {
        "checkout" => service.check_out(number),
        what => service.change(number, what),
    })
}

pub fn diff(dir: &Path, number: u64) -> Result<String> {
    with(dir, |service| service.diff(number))
}

pub fn comment(dir: &Path, pull: &Pull, at: Option<&Place>, text: &str) -> Result<()> {
    with(dir, |service| service.comment(pull.number, &pull.commit, at, text))
}

pub fn reply(dir: &Path, pull: &Pull, thread: &Thread, text: &str) -> Result<()> {
    with(dir, |service| service.reply(pull, thread, text))
}

pub fn resolve(dir: &Path, pull: &Pull, thread: &Thread, on: bool) -> Result<()> {
    with(dir, |service| service.resolve(pull, thread, on))
}

pub fn rewrite(dir: &Path, pull: &Pull, thread: &Thread, note: &str, text: Option<&str>) -> Result<()> {
    let mut notes = pull.remarks.iter().flat_map(|remark| &remark.notes);
    let hidden = notes.find(|other| other.id == note).map_or("", |other| &other.hidden);
    let text = text.map(|text| text.to_owned() + hidden);
    with(dir, |service| service.rewrite(pull, thread, note, text.as_deref()))
}

pub fn submit(dir: &Path, pull: &Pull, review: &Review) -> Result<()> {
    with(dir, |service| service.submit(pull, review))
}

pub fn push(dir: &Path) -> Result<()> {
    git::push_on(dir)
}
