//! Tools for our own agent loop. The loop asks for approval; these just do the work.

use crate::diff::{display_path, file_diff};
use crate::event::{PlanEntry, PlanStatus, Tool, ToolKind};
use crate::rules::{entry, reaches, resolve};
use anyhow::{Context as _, Result, bail, ensure};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::time::Duration;

pub(crate) const MAX_OUTPUT: usize = 30_000;
const MAX_LINES: usize = 2000;
pub(crate) const MAX_FILE: u64 = 10 * 1024 * 1024;

/// How a call touches the machine, which decides whether it needs approval.
#[derive(Clone, Debug, PartialEq)]
pub enum Access {
    None,
    Read(PathBuf),
    Write(PathBuf),
    /// Of a link this is the link, and not what it leads to.
    Delete(PathBuf),
    Shell(String),
}

pub fn definitions(read_only: bool, sandboxed: bool) -> Value {
    let tool = |name: &str, description: &str, properties: Value, required: &[&str]| {
        json!({ "type": "function", "function": {
            "name": name, "description": description,
            "parameters": { "type": "object", "properties": properties, "required": required }
        } })
    };
    let string = |description: &str| json!({ "type": "string", "description": description });
    let number = |description: &str| json!({ "type": "integer", "description": description });
    let mut tools = vec![
        tool(
            "read_file",
            "Read a text file. Lines are numbered in the output.",
            json!({ "path": string("File path, relative to the working folder"), "offset": number("First line, from 1"), "limit": number("Number of lines") }),
            &["path"],
        ),
        tool(
            "list_dir",
            "List a directory.",
            json!({ "path": string("Directory path, relative to the working folder, which is the default") }),
            &[],
        ),
        tool(
            "grep",
            "Search file contents with a regular expression. Leaves out what .gitignore and .debilignore list.",
            json!({
                "pattern": string("Regular expression"),
                "path": string("File or directory to search"),
                "glob": string("Only files matching this glob, such as *.rs")
            }),
            &["pattern"],
        ),
        tool(
            "update_plan",
            "Show the user your task list. Send the whole list each time.",
            json!({ "steps": { "type": "array", "items": { "type": "object", "properties": {
                "text": string("Step"), "status": { "type": "string", "enum": ["pending", "active", "done"] }
            }, "required": ["text", "status"] } } }),
            &["steps"],
        ),
    ];
    if !read_only {
        let mut shell = json!({ "command": string("Command"), "timeout": number("Seconds, default 120, at most 600") });
        if sandboxed {
            shell["outside_sandbox"] = json!({ "type": "boolean", "description":
                "Run it without the sandbox. Only after it failed because of the sandbox: the user is asked" });
        }
        tools.extend([
            tool(
                "edit_file",
                "Replace text in a file. old_string must match exactly and be unique unless replace_all is true.",
                json!({
                    "path": string("File path, relative to the working folder"), "old_string": string("Text to replace"), "new_string": string("Replacement"),
                    "replace_all": { "type": "boolean" }
                }),
                &["path", "old_string", "new_string"],
            ),
            tool(
                "write_file",
                "Create a file or replace its whole content.",
                json!({ "path": string("File path, relative to the working folder"), "content": string("Full content") }),
                &["path", "content"],
            ),
            tool(
                "delete_file",
                "Delete a file.",
                json!({ "path": string("File path, relative to the working folder") }),
                &["path"],
            ),
            tool(
                "bash",
                "Run a shell command in the workspace.",
                shell,
                &["command"],
            ),
        ]);
    }
    json!(tools)
}

fn required<'a>(args: &'a Value, key: &str) -> Result<&'a str> {
    args[key]
        .as_str()
        .with_context(|| format!("missing string argument `{key}`"))
}

/// For arguments that mean nothing when blank, such as a path or a command.
pub(crate) fn filled<'a>(args: &'a Value, key: &str) -> Result<&'a str> {
    let value = required(args, key)?;
    ensure!(!value.trim().is_empty(), "argument `{key}` is empty");
    Ok(value)
}

pub fn access(name: &str, args: &Value, cwd: &Path) -> Result<Access> {
    let path = |key: &str| resolve(cwd, Path::new(args[key].as_str().unwrap_or(".")));
    Ok(match name {
        "read_file" => {
            filled(args, "path")?;
            Access::Read(path("path"))
        }
        "list_dir" | "grep" => Access::Read(path("path")),
        "edit_file" | "write_file" => {
            filled(args, "path")?;
            Access::Write(path("path"))
        }
        "delete_file" => Access::Delete(entry(cwd, Path::new(filled(args, "path")?))),
        "bash" => Access::Shell(filled(args, "command")?.to_owned()),
        "update_plan" => Access::None,
        _ => bail!("there is no tool named `{name}`"),
    })
}

pub fn card(name: &str, args: &Value, cwd: &Path) -> Tool {
    let text = |key: &str| args[key].as_str().unwrap_or_default().to_owned();
    let path = || display_path(&text("path"), cwd);
    let (label, tool, title) = match name {
        "read_file" => ("Read", ToolKind::Read, path()),
        "list_dir" => (
            "List",
            ToolKind::Read,
            if text("path").is_empty() {
                ".".into()
            } else {
                path()
            },
        ),
        "grep" => ("Search", ToolKind::Search, text("pattern")),
        "edit_file" => ("Edit", ToolKind::Edit, path()),
        "write_file" => ("Write", ToolKind::Edit, path()),
        "delete_file" => ("Delete", ToolKind::Edit, path()),
        "bash" => ("Shell", ToolKind::Execute, text("command")),
        other => (other, ToolKind::Other, String::new()),
    };
    Tool {
        name: label.into(),
        title,
        tool,
        input: args.clone(),
        ..Tool::default()
    }
}

pub fn plan(args: &Value) -> Vec<PlanEntry> {
    let steps = args["steps"].as_array().into_iter().flatten();
    steps
        .map(|s| PlanEntry {
            text: s["text"].as_str().unwrap_or_default().into(),
            status: match s["status"].as_str() {
                Some("done") => PlanStatus::Done,
                Some("active") => PlanStatus::Active,
                _ => PlanStatus::Pending,
            },
        })
        .collect()
}

/// The file that a call changes or deletes, what will be in it, and the diff. Nothing is written yet.
/// If the same comes out later, nobody has touched the file.
pub fn prepare(name: &str, args: &Value, cwd: &Path) -> Result<(PathBuf, String, String)> {
    match name {
        "delete_file" => prepare_delete(args, cwd),
        name => prepare_edit(name, args, cwd),
    }
}

/// What deleting a file takes away, as a diff. Links are not followed. In place of a new content
/// this tells which file it is and when it was last touched, as not every change is in the diff.
fn prepare_delete(args: &Value, cwd: &Path) -> Result<(PathBuf, String, String)> {
    use std::os::unix::fs::MetadataExt as _;
    let named = Path::new(filled(args, "path")?);
    let shown = named.display();
    ensure!(crate::store::file_name(named).is_some(), "{shown} is not a file");
    // The folder has to be there as it is written, also in `missing/../notes.txt`.
    let folder = cwd.join(named).parent().unwrap_or(cwd).canonicalize();
    folder.with_context(|| format!("cannot delete {shown}"))?;
    // The link itself goes, not what it leads to.
    let path = entry(cwd, named);
    let about = path.symlink_metadata();
    let about = about.with_context(|| format!("cannot delete {shown}"))?;
    ensure!(
        !about.is_dir(),
        "{shown} is a directory. Delete its files, or use a command"
    );
    let which = (about.dev(), about.ino(), about.len(), about.ctime(), about.ctime_nsec());
    // Of other files than texts there is nothing to show.
    let shows = about.is_file() && about.len() <= MAX_FILE;
    let old = shows.then(|| std::fs::read_to_string(&path).ok()).flatten();
    let diff = old.map(|old| file_diff(&shown.to_string(), Some(&old), None));
    Ok((path, format!("{which:?}"), diff.unwrap_or_default()))
}

/// New content for an edit, with the diff. Nothing is written yet.
fn prepare_edit(name: &str, args: &Value, cwd: &Path) -> Result<(PathBuf, String, String)> {
    let named = Path::new(filled(args, "path")?);
    let path = resolve(cwd, named);
    reaches(cwd, named, &path).with_context(|| format!("cannot edit {}", named.display()))?;
    let shown = display_path(&path.display().to_string(), &resolve(cwd, cwd));
    let old = match std::fs::read_to_string(&path) {
        Ok(text) => Some(text),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(error).with_context(|| format!("cannot edit {shown}")),
    };
    let new = if name == "write_file" {
        required(args, "content")?.to_owned()
    } else {
        let old = old
            .as_deref()
            .with_context(|| format!("{shown} does not exist"))?;
        let (from, to) = (required(args, "old_string")?, required(args, "new_string")?);
        if from.is_empty() {
            bail!("old_string is empty");
        }
        // read_file shows no difference between the two kinds of line ends, so the edit goes by
        // those of the file.
        let windows = old.contains("\r\n");
        let same = |text: &str| match windows {
            true => text.replace("\r\n", "\n").replace('\n', "\r\n"),
            false => text.replace("\r\n", "\n"),
        };
        let (from, to) = match old.contains(from) {
            true if windows => (from.to_owned(), same(to)),
            true => (from.to_owned(), to.to_owned()),
            false => (same(from), same(to)),
        };
        let (from, to) = (from.as_str(), to.as_str());
        match old.matches(from).count() {
            0 => bail!(
                "old_string was not found in {shown}. Read the file and copy the text exactly."
            ),
            1 => old.replacen(from, to, 1),
            _ if args["replace_all"] == true => old.replace(from, to),
            n => bail!(
                "old_string appears {n} times in {shown}. Add surrounding lines or set replace_all."
            ),
        }
    };
    let diff = file_diff(&shown, old.as_deref(), Some(&new));
    Ok((path, new, diff))
}

pub fn write(path: &Path, content: &str) -> Result<()> {
    crate::store::save(path, content.as_bytes())
}

pub fn read_file(args: &Value, cwd: &Path) -> Result<String> {
    let path = resolve(cwd, Path::new(filled(args, "path")?));
    let meta =
        std::fs::metadata(&path).with_context(|| format!("cannot read {}", path.display()))?;
    if meta.is_dir() {
        bail!("{} is a directory, use list_dir", path.display());
    }
    if meta.len() > MAX_FILE {
        bail!("{} is too large ({} bytes)", path.display(), meta.len());
    }
    let bytes = std::fs::read(&path)?;
    if bytes.iter().take(8000).any(|b| *b == 0) {
        bail!("{} is a binary file", path.display());
    }
    let text = String::from_utf8_lossy(&bytes);
    let offset = args["offset"].as_u64().unwrap_or(1).max(1) as usize;
    let limit = (args["limit"].as_u64().unwrap_or(MAX_LINES as u64) as usize).clamp(1, MAX_LINES);
    let total = text.lines().count();
    let mut out = String::new();
    for (n, line) in text.lines().enumerate().skip(offset - 1).take(limit) {
        out.push_str(&format!("{:>5}  {line}\n", n + 1));
        if out.len() > MAX_OUTPUT {
            out.push_str(&format!(
                "[cut at line {} of {total}; use offset to continue]\n",
                n + 1
            ));
            return Ok(out);
        }
    }
    if out.is_empty() {
        return Ok(if total == 0 {
            "[empty file]".into()
        } else {
            format!("[the file has only {total} lines]")
        });
    }
    if offset - 1 + limit < total {
        out.push_str(&format!("[{total} lines in total]\n"));
    }
    Ok(out)
}

pub fn list_dir(args: &Value, cwd: &Path) -> Result<String> {
    let path = resolve(cwd, Path::new(args["path"].as_str().unwrap_or(".")));
    let mut names: Vec<String> = std::fs::read_dir(&path)
        .with_context(|| format!("cannot list {}", path.display()))?
        .flatten()
        .map(|e| {
            let slash = if e.file_type().is_ok_and(|t| t.is_dir()) {
                "/"
            } else {
                ""
            };
            format!("{}{slash}", e.file_name().to_string_lossy())
        })
        .collect();
    names.sort();
    let extra = names.len().saturating_sub(500);
    names.truncate(500);
    if extra > 0 {
        names.push(format!("[{extra} more]"));
    }
    Ok(if names.is_empty() {
        "[empty directory]".into()
    } else {
        names.join("\n")
    })
}

/// What an address answered.
pub enum Page {
    Text(String),
    /// It is at this address now.
    Moved(String),
}

/// A web page as text. No redirect is followed here: the rules have a say about each address.
pub async fn fetch(url: &str) -> Result<Page> {
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(60))
        .build()?;
    let mut response = client.get(url).send().await?;
    let status = response.status();
    let to = response.headers().get("location").filter(|_| status.is_redirection());
    if let Some(to) = to {
        let to = String::from_utf8_lossy(to.as_bytes());
        let to = response.url().join(&to).context("the page moved to an address that is broken")?;
        return Ok(Page::Moved(to.into()));
    }
    ensure!(status.is_success(), "the server answered {status}");
    let kind = response
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_owned();
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        bytes.extend_from_slice(&chunk);
        if bytes.len() as u64 > MAX_FILE {
            break;
        }
    }
    ensure!(
        !bytes.iter().take(8000).any(|b| *b == 0),
        "{url} is not text ({kind})"
    );
    let text = String::from_utf8_lossy(&bytes);
    let text = if kind.contains("html") {
        page_text(&text)
    } else {
        text.into_owned()
    };
    if text.chars().count() <= MAX_OUTPUT {
        return Ok(Page::Text(text));
    }
    let mut text: String = text.chars().take(MAX_OUTPUT).collect();
    text.push_str("\n[the rest was cut]");
    Ok(Page::Text(text))
}

/// HTML without markup. Rough, but enough for a model to read.
fn page_text(html: &str) -> String {
    let replace = |text: &str, pattern: &str, with: &str| {
        regex::Regex::new(pattern)
            .expect("a fixed pattern")
            .replace_all(text, with)
            .into_owned()
    };
    let mut text = html.to_owned();
    for tag in ["script", "style", "svg", "noscript", "head"] {
        text = replace(&text, &format!(r"(?is)<{tag}\b.*?</{tag}\s*>"), " ");
    }
    text = replace(&text, r"(?s)<!--.*?-->", " ");
    text = replace(&text, r"\s+", " ");
    text = replace(&text, r"(?i)<li\b[^>]*>", "\n- ");
    text = replace(
        &text,
        r"(?i)</?(p|div|br|h[1-6]|tr|ul|ol|pre|section|article)\b[^>]*>",
        "\n",
    );
    text = replace(&text, r"(?s)<[^>]*>", "");
    for (from, to) in [
        ("&nbsp;", " "),
        ("&lt;", "<"),
        ("&gt;", ">"),
        ("&quot;", "\""),
        ("&#39;", "'"),
        ("&amp;", "&"),
    ] {
        text = text.replace(from, to);
    }
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

/// Where a text stands in another one, in capitals or not.
pub fn find_text(text: &str, what: &str) -> Vec<std::ops::Range<usize>> {
    let what = regex::RegexBuilder::new(&regex::escape(what))
        .case_insensitive(true)
        .build();
    match what {
        Ok(what) => what
            .find_iter(text)
            .map(|found| found.range())
            .filter(|range| !range.is_empty())
            .collect(),
        // Too long to be looked for.
        Err(_) => Vec::new(),
    }
}

pub async fn bash(
    args: &Value,
    cwd: &Path,
    remove_env: &[String],
    sandbox: Option<&crate::sandbox::Sandbox>,
) -> Result<(String, Option<i32>)> {
    let seconds = args["timeout"].as_u64().unwrap_or(120).clamp(1, 600);
    let output = crate::process::run_shell(
        filled(args, "command")?,
        cwd,
        remove_env,
        sandbox,
        Duration::from_secs(seconds),
        MAX_OUTPUT,
    )
    .await?;
    let mut text = output.text;
    if output.timed_out {
        text.push_str(&format!("\n[stopped after {seconds}s]"));
    }
    if output.left_running {
        text.push_str(
            "\n[Programs this command left in the background were ended with it. Nothing keeps running \
             after a command: do what needs a server in the same command, or ask the user to start it.]",
        );
    }
    Ok((text, output.code))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_is_found_in_any_case() {
        assert_eq!(find_text("Größe, GRÖSSE, größe", "größe"), [0..7, 18..25]);
        assert_eq!(find_text("a.b axb A.B", "a.b"), [0..3, 8..11]);
        assert!(find_text("abc", "").is_empty());
    }

    #[test]
    fn blank_commands_and_paths_are_errors_but_empty_text_is_not() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.txt"), "one two").unwrap();
        assert!(access("bash", &json!({ "command": " " }), dir.path()).is_err());
        assert!(access("edit_file", &json!({ "path": "" }), dir.path()).is_err());
        let args = json!({ "path": "a.txt", "old_string": " two", "new_string": "" });
        assert_eq!(
            prepare_edit("edit_file", &args, dir.path()).unwrap().1,
            "one"
        );
        assert_eq!(
            prepare_edit(
                "write_file",
                &json!({ "path": "b", "content": "" }),
                dir.path()
            )
            .unwrap()
            .1,
            ""
        );
    }

    #[test]
    fn a_path_that_leads_nowhere_deletes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("notes.txt"), "mine").unwrap();
        std::os::unix::fs::symlink("missing/../notes.txt", dir.path().join("link")).unwrap();
        for path in ["notes.txt/missing/..", "missing/../notes.txt", "notes.txt/.", "notes.txt/"] {
            assert!(prepare_delete(&json!({ "path": path }), dir.path()).is_err(), "{path}");
        }
        assert!(prepare_delete(&json!({ "path": "./notes.txt" }), dir.path()).is_ok());
        // A link that leads nowhere can go.
        let link = prepare_delete(&json!({ "path": "link" }), dir.path()).unwrap().0;
        assert_eq!(link.file_name(), Some("link".as_ref()));
    }

    #[test]
    fn a_path_that_leads_nowhere_writes_no_other_file() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("notes.txt"), "mine").unwrap();
        let edit = |path: &str| {
            let args = json!({ "path": path, "content": "x" });
            prepare_edit("write_file", &args, dir.path())
        };
        std::os::unix::fs::symlink("missing/../notes.txt", dir.path().join("link")).unwrap();
        for path in ["notes.txt/missing/..", "missing/../notes.txt", "link"] {
            assert!(edit(path).is_err(), "{path}");
        }
        // What is new may be written, also by a link or in a new folder.
        std::os::unix::fs::symlink("new.txt", dir.path().join("early")).unwrap();
        for path in ["early", "folder/new.txt"] {
            assert!(edit(path).is_ok(), "{path}");
        }
    }

    #[test]
    fn edits_keep_the_line_ends_of_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let edit = |old: &str, from: &str, to: &str| {
            std::fs::write(dir.path().join("a"), old).unwrap();
            let args = json!({ "path": "a", "old_string": from, "new_string": to });
            prepare_edit("edit_file", &args, dir.path()).unwrap().1
        };
        assert_eq!(edit("a\r\nb\r\nc\r\n", "a\nb", "x\ny"), "x\r\ny\r\nc\r\n");
        assert_eq!(edit("a\r\nb\r\n", "a", "x\ny"), "x\r\ny\r\nb\r\n");
        assert_eq!(edit("a\nb\n", "a\r\nb", "x"), "x\n");
    }

    #[tokio::test]
    async fn long_output_keeps_its_end_and_lost_programs_are_told() {
        let dir = tempfile::tempdir().unwrap();
        let run = async |command: &str| {
            let args = json!({ "command": command });
            bash(&args, dir.path(), &[], None).await.unwrap().0
        };
        let long = run("echo first; seq 1 20000; echo 'error: last'").await;
        assert!(long.starts_with("first") && long.contains("left out here"));
        assert!(long.ends_with("error: last\n") && long.len() < MAX_OUTPUT + 200);
        let begin = std::time::Instant::now();
        let server = run("sleep 30 & echo started").await;
        assert!(
            server.contains("started") && server.contains("ended with it"),
            "{server}"
        );
        assert!(begin.elapsed() < Duration::from_secs(10));
        assert_eq!(run("echo a | cat").await, "a\n");
    }
}
