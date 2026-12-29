//! The other side of the table in `customize`: the files are on this computer.

use super::*;
use anyhow::anyhow;

pub fn load(cwd: &Path, trusted: bool) -> Customizations {
    let real = |path: &Path| path.canonicalize().unwrap_or_else(|_| path.into());
    let root = crate::git::root(cwd).map_or_else(|| real(cwd), |root| real(&root));
    // Only a worktree has a file there.
    let store = root.join(".git").is_file().then(|| crate::git::store(cwd));
    let origin = store.flatten().filter(|store| store.ends_with(".git"));
    let origin = origin.and_then(|store| Some(real(store.parent()?)));
    let mut loader = Loader {
        trusted,
        cwd: real(cwd),
        origin: origin.filter(|o| *o != root),
        root,
        ..Loader::default()
    };
    let (root, cwd) = (loader.root.clone(), loader.cwd.clone());
    loader.switches(&Loader::folders(&root, &cwd));
    loader.user();
    for plugin in children(&plugins_dir()) {
        let hidden = plugin
            .file_name()
            .is_some_and(|n| n.as_encoded_bytes()[0] == b'.');
        if plugin.is_dir() && !hidden {
            loader.plugin(&plugin);
        }
    }
    loader.project();
    loader.system(&[Path::new("/etc/debil"), Path::new("/etc/windsurf")], 0);
    let mut found = loader.finish();
    // A long path hides what is wrong with the file.
    for problem in &mut found.problems {
        if let Some(rest) = below(problem, &root) {
            *problem = rest;
        } else if let Some(rest) = below(problem, &crate::config::home()) {
            *problem = format!("~{}{rest}", std::path::MAIN_SEPARATOR);
        }
    }
    found
}

pub fn after_worktree(project: &Path, tree: &Path, trusted: bool) -> Result<()> {
    let hooks = load(project, trusted).hooks;
    for hook in hooks.iter().filter(|h| h.event == "post_setup_worktree") {
        let failed = |why: &str| {
            Err(anyhow!(
                "The new worktree was removed again, since its setup hook “{}” failed: {why}",
                hook.command
            ))
        };
        let extra = [("ROOT_WORKSPACE_PATH", project)];
        let payload = json!({});
        let work = run_hook(hook, tree, &payload, &extra);
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build();
        match runtime?.block_on(work) {
            Ok((Some(0), ..)) => {}
            Ok((_, _, error)) => return failed(error.trim()),
            Err(error) => return failed(&format!("{error:#}")),
        }
    }
    Ok(())
}

pub fn set_server_disabled(server: &McpServer, disabled: bool) -> Result<()> {
    let file = server.path.file_name().unwrap_or_default();
    let ours = ["mcp_config.json", "mcp_config.local.json"].map(|name| file == name);
    let ours = ours.contains(&true) && !matches!(server.scope, Scope::Plugin(_));
    let mut off = servers_off();
    let entry = (server.path.clone(), server.name.clone());
    let known = off.contains(&entry);
    off.retain(|e| *e != entry);
    if !ours && disabled {
        off.push(entry);
    }
    if !ours || known {
        crate::store::write_json(&crate::config::config_dir().join("servers_off.json"), &off)?;
    }
    if !ours {
        return Ok(());
    }
    edit_json(&server.path, |top| {
        let servers = top.object_value("mcpServers");
        let entry = servers.and_then(|s| s.object_value(&server.name));
        let entry = entry.ok_or_else(|| anyhow!("{} is not in it", server.name))?;
        match entry.get("disabled") {
            Some(old) => old.set_value(disabled.into()),
            None => drop(entry.append("disabled", disabled.into())),
        }
        Ok(())
    })
}

pub fn keep_out_of_git(file: &Path) -> Result<()> {
    let (Some(dir), Some(name)) = (file.parent(), file.file_name()) else {
        return Ok(());
    };
    let name = name.to_string_lossy();
    let ignored = git(&["check-ignore", "--quiet", &name], dir).is_ok();
    if ignored || crate::git::root(dir).is_none() {
        return Ok(());
    }
    let list = dir.join(".gitignore");
    let mut text = std::fs::read_to_string(&list).unwrap_or_default();
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    text.push_str(&format!("{name}\n"));
    Ok(std::fs::write(list, text)?)
}
