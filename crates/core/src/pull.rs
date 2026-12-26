//! The pull request of a branch, through GitHub's `gh` command. All blocking.

use crate::git;
use anyhow::{Context as _, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::Path;
use std::process::Command;

const FIELDS: &str = "number,title,url,state,isDraft,reviewDecision,mergeable,statusCheckRollup,\
                      headRefName,headRefOid,baseRefName,comments,reviews";
const THREADS: &str = "query($owner:String!,$name:String!,$number:Int!){\
    repository(owner:$owner,name:$name){pullRequest(number:$number){reviewThreads(first:100){\
    nodes{isResolved path line comments(first:50){nodes{author{login} body url}}}}}}}";
/// The end of a log says what went wrong.
const LOG: usize = 12_000;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    #[default]
    Open,
    Draft,
    Merged,
    Closed,
}

/// What the list of sessions shows.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Badge {
    pub number: u64,
    pub url: String,
    pub state: State,
    pub failing: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Outcome {
    Failed,
    Pending,
    Passed,
    Skipped,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Check {
    pub name: String,
    pub outcome: Outcome,
    pub url: String,
}

/// A comment, a review, or a discussion of some lines.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Remark {
    pub author: String,
    /// All of a discussion, with the names of who answered.
    pub text: String,
    pub place: Option<(String, Option<u64>)>,
    pub url: String,
    pub resolved: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Pull {
    pub number: u64,
    pub title: String,
    pub url: String,
    pub state: State,
    pub base: String,
    pub head: String,
    /// The last commit that the server has, and how many are only here.
    #[serde(default)]
    pub commit: String,
    #[serde(default)]
    pub unpushed: usize,
    /// Why the discussions of lines are not among the remarks.
    #[serde(default)]
    pub unread: Option<String>,
    /// Approved, changes requested or review required, in words. Empty if nobody has to look.
    pub review: String,
    pub conflicts: bool,
    pub checks: Vec<Check>,
    pub remarks: Vec<Remark>,
}

impl Pull {
    pub fn badge(&self) -> Badge {
        Badge {
            number: self.number,
            url: self.url.clone(),
            state: self.state,
            failing: self.checks.iter().any(|c| c.outcome == Outcome::Failed),
        }
    }

    pub fn open(&self) -> bool {
        matches!(self.state, State::Open | State::Draft)
    }
}

fn gh(dir: &Path, args: &[&str]) -> Result<String> {
    let mut command = Command::new("gh");
    command
        .args(args)
        .current_dir(dir)
        .env("GH_PROMPT_DISABLED", "1")
        .env("NO_COLOR", "1");
    // It starts git, for example to push.
    let ignored = crate::git::guard(&mut command, dir, true)?;
    let output = match command.output() {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            bail!(
                "Install GitHub's `gh` command and run `gh auth login` to work with pull requests."
            )
        }
        output => output?,
    };
    if !output.status.success() {
        let error = String::from_utf8_lossy(&output.stderr);
        bail!("{}{}", error.trim(), crate::git::left_out(&ignored));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// Text without what GitHub hides or bots add around it.
fn readable(body: &str) -> String {
    let mut text = String::new();
    let mut rest = body;
    while let Some((before, after)) = rest.split_once("<!--") {
        text.push_str(before);
        rest = after.split_once("-->").map_or("", |(_, tail)| tail);
    }
    text.push_str(rest);
    text.trim().to_owned()
}

fn author(value: &Value) -> String {
    let name = value["author"]["login"].as_str();
    name.unwrap_or("someone").to_owned()
}

fn check(value: &Value) -> Option<Check> {
    let text = |key: &str| value[key].as_str().unwrap_or_default();
    // Either a check run or an older commit status.
    let name = value["name"].as_str().or(value["context"].as_str())?;
    let done = text("conclusion").to_owned() + text("state");
    let outcome = match done.as_str() {
        "SUCCESS" => Outcome::Passed,
        "NEUTRAL" | "SKIPPED" => Outcome::Skipped,
        "" | "PENDING" | "EXPECTED" => Outcome::Pending,
        _ => Outcome::Failed,
    };
    let workflow = text("workflowName");
    Some(Check {
        name: if workflow.is_empty() {
            name.into()
        } else {
            format!("{workflow} / {name}")
        },
        outcome,
        url: (text("detailsUrl").to_owned() + text("targetUrl")),
    })
}

fn parse(value: &Value, threads: &Value) -> Result<Pull> {
    let text = |key: &str| value[key].as_str().unwrap_or_default().to_owned();
    let list = |value: &Value| value.as_array().cloned().unwrap_or_default();
    // A check that ran again is there twice, and only its last run counts.
    let mut runs = list(&value["statusCheckRollup"]);
    runs.sort_by_key(|run| run["startedAt"].as_str().unwrap_or_default().to_owned());
    let mut checks: Vec<Check> = Vec::new();
    for run in runs.iter().filter_map(check) {
        checks.retain(|c| c.name != run.name);
        checks.push(run);
    }
    checks.sort_by(|a, b| (a.outcome, &a.name).cmp(&(b.outcome, &b.name)));
    let mut remarks: Vec<Remark> = Vec::new();
    for thread in list(threads) {
        let comments = list(&thread["comments"]["nodes"]);
        let Some(first) = comments.first() else {
            continue;
        };
        let mut said = readable(first["body"].as_str().unwrap_or_default());
        for answer in &comments[1..] {
            let body = readable(answer["body"].as_str().unwrap_or_default());
            said.push_str(&format!("\n\n**{}:** {body}", author(answer)));
        }
        remarks.push(Remark {
            author: author(first),
            text: said,
            place: thread["path"]
                .as_str()
                .map(|path| (path.to_owned(), thread["line"].as_u64())),
            url: first["url"].as_str().unwrap_or_default().into(),
            resolved: thread["isResolved"] == true,
        });
    }
    // What was said about all of it comes after the lines, as it is less to act on.
    for remark in list(&value["reviews"])
        .iter()
        .chain(&list(&value["comments"]))
    {
        let said = readable(remark["body"].as_str().unwrap_or_default());
        if said.is_empty() || remark["isMinimized"] == true {
            continue;
        }
        remarks.push(Remark {
            author: author(remark),
            text: said,
            place: None,
            url: match remark["url"].as_str() {
                Some(url) => url.into(),
                None => text("url"),
            },
            resolved: false,
        });
    }
    Ok(Pull {
        number: value["number"].as_u64().context("no pull request")?,
        title: text("title"),
        url: text("url"),
        state: match text("state").as_str() {
            "MERGED" => State::Merged,
            "CLOSED" => State::Closed,
            _ if value["isDraft"] == true => State::Draft,
            _ => State::Open,
        },
        base: text("baseRefName"),
        head: text("headRefName"),
        commit: text("headRefOid"),
        unpushed: 0,
        unread: None,
        review: match text("reviewDecision").as_str() {
            "APPROVED" => "Approved",
            "CHANGES_REQUESTED" => "Changes requested",
            "REVIEW_REQUIRED" => "Review required",
            _ => "",
        }
        .into(),
        conflicts: text("mergeable") == "CONFLICTING",
        checks,
        remarks,
    })
}

/// The pull request of the branch that is checked out, if there is one.
pub fn find(dir: &Path) -> Result<Option<Pull>> {
    if let Some(host) = crate::host::of(dir) {
        return host.call("pull.find", (dir,));
    }
    ensure!(
        !git::remotes(dir).is_empty(),
        "This folder has no remote repository. Add one with `git remote add`."
    );
    let answer = match gh(dir, &["pr", "view", "--json", FIELDS]) {
        Ok(answer) => answer,
        // The words differ by version, and a new branch has no upstream yet.
        Err(error) if error.to_string().contains("no pull requests found") => return Ok(None),
        Err(error) if error.to_string().contains("no open pull requests") => return Ok(None),
        Err(error) => return Err(error),
    };
    let value: Value = serde_json::from_str(&answer)?;
    let (threads, unread) = match threads(dir, &value) {
        Ok(threads) => (threads, None),
        Err(error) => (Value::Null, Some(format!("{error:#}"))),
    };
    let pull = parse(&value, &threads)?;
    Ok(Some(Pull {
        unpushed: git::since(dir, &pull.commit).unwrap_or_default(),
        unread,
        ..pull
    }))
}

fn threads(dir: &Path, pull: &Value) -> Result<Value> {
    let url = pull["url"].as_str().unwrap_or_default();
    let mut parts = url.trim_start_matches("https://").split('/');
    let (Some(host), Some(owner), Some(name)) = (parts.next(), parts.next(), parts.next()) else {
        bail!("unknown address {url}");
    };
    let answer = gh(
        dir,
        &[
            "api",
            "graphql",
            "--hostname",
            host,
            "-f",
            &format!("query={THREADS}"),
            "-f",
            &format!("owner={owner}"),
            "-f",
            &format!("name={name}"),
            "-F",
            &format!("number={}", pull["number"]),
        ],
    )?;
    let mut answer: Value = serde_json::from_str(&answer)?;
    let threads = &mut answer["data"]["repository"]["pullRequest"]["reviewThreads"]["nodes"];
    Ok(threads.take())
}

/// The part of the address after a name, such as the 5 in `…/job/5`.
fn number_after<'a>(url: &'a str, name: &str) -> Option<&'a str> {
    let (_, rest) = url.split_once(&format!("/{name}/"))?;
    let end = rest.find(|c: char| !c.is_ascii_digit());
    let number = &rest[..end.unwrap_or(rest.len())];
    (!number.is_empty()).then_some(number)
}

/// The end of what a failed check wrote. Only GitHub Actions keeps logs where `gh` finds them.
pub fn log_of(dir: &Path, check: &Check) -> Result<String> {
    if let Some(host) = crate::host::of(dir) {
        return host.call("pull.log_of", (dir, check));
    }
    let job = number_after(&check.url, "job").context("this check keeps its log elsewhere")?;
    let log = gh(dir, &["run", "view", "--job", job, "--log-failed"])?;
    let mut text = String::new();
    for line in log.lines() {
        // Job, step, then the time and the text.
        let line = line.splitn(3, '\t').last().unwrap_or_default();
        let line = match line.split_once(' ') {
            Some((time, rest)) if time.ends_with('Z') && time.contains('T') => rest,
            _ => line,
        };
        text.push_str(line);
        text.push('\n');
    }
    let from = text.len().saturating_sub(LOG);
    let from = (from..text.len()).find(|i| text.is_char_boundary(*i));
    Ok(text[from.unwrap_or(0)..].trim().to_owned())
}

/// The branch a pull request would go into.
pub fn default_branch(dir: &Path) -> Option<String> {
    if let Some(host) = crate::host::of(dir) {
        return host.call("pull.default_branch", (dir,)).unwrap_or_default();
    }
    let remote = git::remotes(dir).into_iter().next()?;
    if let Some(branch) = git::remote_head(dir, &remote) {
        return Some(branch);
    }
    let answer = gh(dir, &["repo", "view", "--json", "defaultBranchRef"]).ok()?;
    let value: Value = serde_json::from_str(&answer).ok()?;
    let name = value["defaultBranchRef"]["name"].as_str()?;
    Some(name.to_owned())
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct New {
    pub title: String,
    pub body: String,
    pub base: String,
    /// Made from the current state if another branch is checked out.
    pub branch: String,
    /// The branch that was checked out when a person looked at the form.
    pub from: Option<String>,
    pub draft: bool,
}

/// A branch that everybody works from. Nothing is pushed to it without a pull request.
fn is_main(dir: &Path, branch: &str) -> bool {
    match default_branch(dir) {
        Some(main) => main == branch,
        None => matches!(branch, "main" | "master" | "trunk"),
    }
}

/// Pushes the branch and opens a pull request for it.
pub fn create(dir: &Path, new: &New) -> Result<()> {
    if let Some(host) = crate::host::of(dir) {
        return host.call("pull.create", (dir, new));
    }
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
    let mut args = vec![
        "pr",
        "create",
        "--title",
        &new.title,
        "--body",
        &new.body,
        "--base",
        &new.base,
        "--head",
        &new.branch,
    ];
    if new.draft {
        args.push("--draft");
    }
    gh(dir, &args).map(drop)
}

/// `how` is squash, merge or rebase. Fails if the server has other commits than `commit`,
/// the last one that a person looked at.
pub fn merge(dir: &Path, number: u64, how: &str, commit: &str) -> Result<()> {
    if let Some(host) = crate::host::of(dir) {
        return host.call("pull.merge", (dir, number, how, commit));
    }
    let (number, how) = (number.to_string(), format!("--{how}"));
    let args = ["pr", "merge", &number, &how, "--match-head-commit", commit];
    gh(dir, &args).map(drop)
}

/// `what` is ready, close, reopen or checkout.
pub fn change(dir: &Path, number: u64, what: &str) -> Result<()> {
    if let Some(host) = crate::host::of(dir) {
        return host.call("pull.change", (dir, number, what));
    }
    gh(dir, &["pr", what, &number.to_string()]).map(drop)
}

/// Sends new commits to the pull request of the branch.
pub fn push(dir: &Path) -> Result<()> {
    if let Some(host) = crate::host::of(dir) {
        return host.call("pull.push", (dir,));
    }
    git::push_on(dir)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn never_pushes_to_the_main_branch() {
        let dir = git::tests::repo();
        let p = dir.path();
        let run = |dir: &Path, args: &[&str]| {
            let done = Command::new("git").arg("-C").arg(dir).args(args).output();
            let done = done.unwrap();
            assert!(done.status.success(), "{args:?}");
            String::from_utf8(done.stdout).unwrap().trim().to_owned()
        };
        std::fs::write(p.join("a"), "1").unwrap();
        git::commit_all(p, "first").unwrap();
        let far = tempfile::tempdir().unwrap();
        run(far.path(), &["init", "-q", "--bare", "-b", "main"]);
        run(
            p,
            &["remote", "add", "origin", &far.path().to_string_lossy()],
        );
        run(p, &["push", "-q", "-u", "origin", "main"]);
        run(p, &["remote", "set-head", "origin", "main"]);
        std::fs::write(p.join("a"), "2").unwrap();
        git::commit_all(p, "second").unwrap();
        let first = run(far.path(), &["rev-parse", "main"]);
        let new = |branch: &str, from: &str| New {
            title: "T".into(),
            body: String::new(),
            base: "develop".into(),
            branch: branch.into(),
            from: Some(from.into()),
            draft: false,
        };
        let error = create(p, &new("main", "main")).unwrap_err().to_string();
        assert!(error.contains("main branch"), "{error}");
        let error = create(p, &new("fix", "other")).unwrap_err().to_string();
        assert!(error.contains("on the branch main now"), "{error}");
        assert_eq!(run(far.path(), &["rev-parse", "main"]), first);
        assert_eq!(git::since(p, &first), Some(1));
        run(p, &["switch", "-q", "-c", "fix"]);
        push(p).unwrap();
        std::fs::write(p.join("a"), "3").unwrap();
        git::commit_all(p, "third").unwrap();
        push(p).unwrap();
        let last = run(p, &["rev-parse", "HEAD"]);
        assert_eq!(run(far.path(), &["rev-parse", "fix"]), last);
        assert_eq!(run(far.path(), &["rev-parse", "main"]), first);
    }

    #[test]
    fn reads_what_gh_says() {
        // Shaped like the answer for a pull request of cli/cli in December 2026.
        let value = json!({
            "number": 7, "title": "Fix it", "url": "https://github.com/a/b/pull/7", "state": "OPEN",
            "isDraft": false, "reviewDecision": "REVIEW_REQUIRED", "mergeable": "CONFLICTING",
            "baseRefName": "main", "headRefName": "fix",
            "statusCheckRollup": [
                { "__typename": "CheckRun", "name": "lint", "workflowName": "CI", "status": "COMPLETED",
                  "startedAt": "2026-12-02T10:00:00Z",
                  "conclusion": "SUCCESS", "detailsUrl": "https://github.com/a/b/actions/runs/1/job/2" },
                { "__typename": "CheckRun", "name": "test", "workflowName": "CI", "status": "IN_PROGRESS",
                  "conclusion": "", "detailsUrl": "" },
                { "__typename": "CheckRun", "name": "lint", "workflowName": "CI", "status": "COMPLETED",
                  "startedAt": "2026-12-01T10:00:00Z", "conclusion": "FAILURE", "detailsUrl": "" },
                { "__typename": "StatusContext", "context": "deploy", "state": "FAILURE", "targetUrl": "https://x.example" }
            ],
            "comments": [
                { "author": { "login": "bot" }, "body": "<!-- hidden -->\nHello", "url": "u1", "isMinimized": false },
                { "author": { "login": "bot" }, "body": "<!-- only this -->", "url": "u2" }
            ],
            "reviews": [{ "author": { "login": "ann" }, "body": "" }]
        });
        let threads = json!([{ "isResolved": true, "path": "src/a.rs", "line": 3, "comments": { "nodes": [
            { "author": { "login": "ann" }, "body": "Why?", "url": "u3" },
            { "author": null, "body": "Because.", "url": "u4" } ] } }]);
        let pull = parse(&value, &threads).unwrap();
        let outcomes: Vec<_> = (pull.checks.iter())
            .map(|c| (c.name.as_str(), c.outcome))
            .collect();
        assert_eq!(
            outcomes,
            [
                ("deploy", Outcome::Failed),
                ("CI / test", Outcome::Pending),
                ("CI / lint", Outcome::Passed)
            ]
        );
        assert!(pull.conflicts && pull.badge().failing && pull.open());
        assert_eq!(pull.review, "Review required");
        assert_eq!(pull.remarks.len(), 2);
        assert_eq!(pull.remarks[0].text, "Why?\n\n**someone:** Because.");
        assert_eq!(pull.remarks[0].place, Some(("src/a.rs".into(), Some(3))));
        assert!(pull.remarks[0].resolved);
        assert_eq!(pull.remarks[1].text, "Hello");
        assert_eq!(number_after(&pull.checks[2].url, "job"), Some("2"));
    }
}
