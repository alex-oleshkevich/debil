use super::*;

fn words(line: &str) -> Vec<String> {
    line.split(' ').map(String::from).collect()
}

#[test]
fn prompts_are_known_from_programs() {
    for line in [
        "bash", "-zsh", "/bin/sh -i", "bash --rcfile x", "bash --norc", "python3", "python3.13 -q", "python -i a.py",
        "node", "ssh host", "tmux: client", "su -", "bash -i -c x", "deno repl", "docker exec -it x sh", "busybox sh", "perl -de 1", "psql",
    ] {
        assert!(runs_what_is_typed(&words(line)), "{line}");
    }
    for line in ["./todo", "vim a", "bash -c ./todo", "bash run.sh", "python app.py -i", "python -m app", "node app.js", "nodemon", "pythonic", "docker ps", "perl a.pl"] {
        assert!(!runs_what_is_typed(&words(line)), "{line}");
    }
}

#[test]
fn typed_commands_are_put_together() {
    let keys = |names: &[&str]| strokes(&json!({ "action": "keys", "keys": names })).unwrap();
    let text = |text: &str| strokes(&json!({ "action": "type", "text": text })).unwrap();
    let line = |text: &str, unsure| Line { text: text.into(), unsure };
    let fresh = Line::default();
    let pushed = typed_lines(&line("git pu", false), &keys(&["s", "x", "Backspace", "h", "Enter"]));
    assert_eq!(pushed, [line("git push", false), fresh.clone()]);
    assert_eq!(typed_lines(&fresh, &text("a\nb")), [line("a", false), line("b", false)]);
    // The line on the screen may be another one now, and stays so until the next Enter.
    for key in ["ctrl+c", "Escape", "Up", "Tab", "Delete", "alt+b", "Home"] {
        let lines = typed_lines(&line("abc", false), &keys(&[key, "d", "Enter", "e"]));
        assert_eq!(lines, [line("abcd", true), line("e", false)], "{key}");
    }
    assert!(typed_lines(&fresh, &text("gi\tpush\n"))[0].unsure);
    assert_eq!(typed_lines(&fresh, &keys(&["a", "ctrl+j"])).len(), 2);
    assert!(strokes(&json!({ "action": "type", "text": "\u{1b}[A" })).is_err());
    assert!(strokes(&json!({ "action": "keys", "keys": [] })).is_err());
}

async fn begin(hub: &Arc<Hub>, folder: &Path, command: &str, agent: bool) -> Result<u64> {
    let start = Start {
        command,
        folder,
        size: Size::new(40, 6).unwrap(),
        light: None,
        agent,
        remove_env: &["SECRET_KEY".into()],
        sandbox: None,
    };
    hub.start("s", start)?;
    Ok(hub.look("s").unwrap().number)
}

const MENU: &str = r#"stty -echo -icanon; trap 'printf "\033[Hnow $(stty size) "' WINCH
printf '\033[?1000h\033[?1006h\033[2J\033[Hready \033[31mred\033[0m'
while :; do IFS= read -rn1 key || continue; [ "$key" = q ] && exit 3; printf '\033[2;1H<%q>' "$key"; done"#;

#[tokio::test]
async fn an_agent_sees_and_uses_a_program() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("menu.sh"), MENU).unwrap();
    let hub = Hub::new();
    let number = begin(&hub, dir.path(), "bash menu.sh", true).await.unwrap();
    let act = async |args: Value| hub.act("s", number, &args).await;
    let seen = act(json!({ "action": "wait", "text": "ready" })).await.unwrap();
    assert!(seen.contains("40 × 6. Runs") && seen.contains("  1 ready red\n"), "{seen}");
    assert!(seen.contains("row 1, column 7–9: red\n"), "{seen}");
    act(json!({ "action": "keys", "keys": ["j"] })).await.unwrap();
    let seen = act(json!({ "action": "wait", "text": "<j>" })).await.unwrap();
    assert!(!seen.contains("did not appear"), "{seen}");
    act(json!({ "action": "resize", "columns": 30, "rows": 5 })).await.unwrap();
    act(json!({ "action": "keys", "keys": ["x"] })).await.unwrap();
    let seen = act(json!({ "action": "wait", "text": "now 5 30" })).await.unwrap();
    assert!(!seen.contains("did not appear"), "{seen}");
    act(json!({ "action": "click", "column": 3, "row": 2 })).await.unwrap();
    let seen = act(json!({ "action": "wait", "text": "<m>", "seconds": 3 })).await.unwrap();
    assert!(!seen.contains("did not appear"), "the end of the report: {seen}");
    assert!(act(json!({ "action": "click", "column": 31, "row": 1 })).await.is_err());
    let late = act(json!({ "action": "wait", "text": "never", "seconds": 1 })).await.unwrap();
    assert!(late.starts_with("“never” did not appear in 1 s."), "{late}");

    hub.take("s", true);
    let refused = act(json!({ "action": "keys", "keys": ["q"] })).await.unwrap_err();
    assert_eq!(refused.to_string(), TAKEN);
    assert!(act(json!({ "action": "read" })).await.is_ok());
    hub.take("s", false);
    let seen = act(json!({ "action": "keys", "keys": ["q"] })).await.unwrap();
    assert!(seen.contains("Ended with code 3"), "{seen}");
    assert!(hub.failure("s").is_some());
}

#[tokio::test]
async fn a_program_that_is_missing_floods_or_hangs() {
    let dir = tempfile::tempdir().unwrap();
    let hub = Hub::new();
    let number = begin(&hub, dir.path(), "no-such-program", true).await.unwrap();
    let ended = async |number| {
        while hub.still("s", number, true).unwrap().end.is_none() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        hub.told("s").unwrap()
    };
    let limit = Duration::from_secs(20);
    let told = tokio::time::timeout(limit, ended(number)).await.unwrap();
    assert!(told.contains("was not found"), "{told}");

    begin(&hub, dir.path(), "sleep 0.6; echo late; sleep 9", true).await.unwrap();
    hub.settle("s").await;
    assert!(hub.told("s").unwrap().contains("late"), "a program that starts slowly");

    let number = begin(&hub, dir.path(), "yes 0123456789", true).await.unwrap();
    let begun = Instant::now();
    hub.settle("s").await;
    let told = hub.told("s").unwrap();
    assert!(begun.elapsed() < Duration::from_secs(5) && told.len() < 1000, "{told}");
    let wait = json!({ "action": "wait", "text": "never", "seconds": 1 });
    let told = tokio::time::timeout(limit, hub.act("s", number, &wait)).await.expect("waits for ever").unwrap();
    assert!(told.contains("did not appear in 1 s"), "{told}");
    let told = hub.act("s", number, &json!({ "action": "stop" })).await.unwrap();
    assert!(told.contains("Stopped"), "{told}");

    let line = "trap '' HUP TERM INT; echo deaf; while :; do sleep 0.1; done";
    let number = begin(&hub, dir.path(), line, true).await.unwrap();
    hub.act("s", number, &json!({ "action": "wait", "text": "deaf" })).await.unwrap();
    let told = hub.act("s", number, &json!({ "action": "stop" })).await.unwrap();
    assert!(told.contains("Stopped (signal 9)"), "{told}");
    assert!(hub.act("s", number - 1, &json!({ "action": "read" })).await.is_err(), "an answer about another run");
}

#[tokio::test]
async fn nobody_types_into_a_shell_or_over_the_person() {
    let dir = tempfile::tempdir().unwrap();
    let hub = Hub::new();
    let number = begin(&hub, dir.path(), "env PS1=here: bash --norc", true).await.unwrap();
    hub.act("s", number, &json!({ "action": "wait", "text": "here:" })).await.unwrap();
    for args in [json!({ "action": "type", "text": "touch x\n" }), json!({ "action": "keys", "keys": ["a"] })] {
        assert_eq!(hub.act("s", number, &args).await.unwrap_err().to_string(), SHELL);
    }
    // A shell that a program opens is found too.
    std::fs::write(dir.path().join("app"), "read -rn1 x; PS1=inner: bash --norc -i").unwrap();
    let number = begin(&hub, dir.path(), "bash app", true).await.unwrap();
    hub.act("s", number, &json!({ "action": "keys", "keys": ["a"] })).await.unwrap();
    hub.act("s", number, &json!({ "action": "wait", "text": "inner:" })).await.unwrap();
    let typed = hub.act("s", number, &json!({ "action": "type", "text": "touch x\n" })).await;
    assert_eq!(typed.unwrap_err().to_string(), SHELL);
    assert!(!dir.path().join("x").exists());

    // The leader of the group is our own shell, and the prompt is another member of it.
    for (line, sign) in [("cd .; python3 -q", ">>>"), ("true; env PS1=in: script -qc 'bash --norc' /dev/null", "in:")] {
        let number = begin(&hub, dir.path(), line, true).await.unwrap();
        let seen = hub.act("s", number, &json!({ "action": "wait", "text": sign })).await.unwrap();
        assert!(seen.contains(sign), "{seen}");
        let typed = hub.act("s", number, &json!({ "action": "type", "text": "1\n" })).await;
        assert_eq!(typed.unwrap_err().to_string(), SHELL, "{line}");
    }

    begin(&hub, dir.path(), "cat", false).await.unwrap();
    assert!(begin(&hub, dir.path(), "cat", true).await.is_err());
    hub.close("s");
    assert!(hub.look("s").is_none());
}
