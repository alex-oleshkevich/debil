//! Sessions on servers used to be kept by the app. They move here, where the work is.

use super::*;
use crate::store::{SessionMeta, write_json};
use anyhow::ensure;

/// A session as the app had it. The pictures came before it.
#[derive(Serialize, Deserialize)]
pub(crate) struct Parcel {
    pub meta: SessionMeta,
    /// The lines of its transcript.
    pub events: String,
    /// The name of the file and its text.
    pub plan: Option<(String, String)>,
}

/// How many events there are, which tells whether all have arrived.
pub(crate) fn count(events: &str) -> usize {
    let is_event = |line: &&str| serde_json::from_str::<Event>(line).is_ok();
    events.lines().filter(is_event).count()
}

/// Keeps it in `home`, together with what the agent knows, which was in `old`. The server
/// does not know of it yet. Tells how many events can be read back.
#[cfg(unix)]
pub(super) fn take(home: &Path, old: &Path, parcel: Parcel) -> Result<usize> {
    let Parcel {
        mut meta,
        events,
        plan,
    } = parcel;
    ensure!(uuid::Uuid::parse_str(&meta.id).is_ok(), "{} is not a session", meta.id);
    let (from, to) = (session_dir(old, &meta.id), session_dir(home, &meta.id));
    std::fs::create_dir_all(&to)?;
    for name in ["context.json", "sidekick.json"] {
        if from.join(name).exists() {
            std::fs::copy(from.join(name), to.join(name))?;
        }
    }
    // Copies of the project that subagents work in cannot change their place.
    let agents = to.join("agents");
    if from.join("agents").exists() && !agents.exists() {
        std::os::unix::fs::symlink(from.join("agents"), agents)?;
    }
    let memory = |root: &Path| project_dir(root, meta.project()).join("memory.md");
    let (known, notes) = (memory(old), memory(home));
    if known.exists() && !notes.exists() {
        host::write(&notes, std::fs::read(known)?)?;
    }
    if let Some((name, text)) = plan {
        let name = Path::new(&name).file_name().unwrap_or_default().to_string_lossy();
        let mut file = home.join("plans").join(&*name);
        if std::fs::read_to_string(&file).is_ok_and(|other| other != text) {
            file.set_file_name(format!("{}-{name}", meta.id));
        }
        host::write(&file, text)?;
        meta.plan_file = Some(file);
    }
    let place = to.join("events.jsonl");
    host::write(&place, events)?;
    let found = count(&std::fs::read_to_string(place)?);
    // Without this it is not a session, so it comes last.
    write_json(&to.join("meta.json"), &meta)?;
    Ok(found)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::event::{Body, Item};

    #[test]
    fn a_session_arrives_with_what_its_agent_knows() {
        let temp = tempfile::tempdir().unwrap();
        let (old, home) = (temp.path().join("old"), temp.path().join("home"));
        let meta = SessionMeta {
            cwd: "/work".into(),
            ..SessionMeta::default()
        };
        let from = session_dir(&old, &meta.id);
        host::write(&from.join("context.json"), "[1]").unwrap();
        host::write(&from.join("agents/a.json"), "{}").unwrap();
        host::write(&home.join("plans/plan.md"), "another one").unwrap();
        let item = Item::new("a", None, Body::Assistant { text: "Hello".into() });
        let line = serde_json::to_string(&Event::Item(item)).unwrap();
        let parcel = || Parcel {
            meta: meta.clone(),
            events: format!("{line}\nhalf a li\n{line}\n"),
            plan: Some(("plan.md".into(), "the plan".into())),
        };
        // It may come twice, if the answer to the first one was lost.
        for _ in 0..2 {
            assert_eq!(take(&home, &old, parcel()).unwrap(), 2);
        }
        let to = session_dir(&home, &meta.id);
        assert_eq!(std::fs::read(to.join("context.json")).unwrap(), b"[1]");
        assert!(to.join("agents/a.json").exists());
        let kept: SessionMeta = crate::store::read_json(&to.join("meta.json")).unwrap();
        let plan = kept.plan_file.unwrap();
        assert_eq!(std::fs::read_to_string(plan).unwrap(), "the plan");
        // Nothing of it is left once it is deleted.
        crate::store::delete_session(&to).unwrap();
        assert!(!to.exists() && !from.exists());
    }
}
