//! Any agent that speaks the Agent Client Protocol (v1) over stdio.
//!
//! The agent runs commands itself and decides when to ask. We offer file access inside
//! the workspace and no terminals.

use super::{Io, LOST, SessionSpec};
use crate::diff::{display_path, file_diff};
use crate::event::*;
use crate::process::Launch;
use crate::rules::{Effect, Subject};
use crate::wire::{AUTH_REQUIRED, Message, Wire};
use agent_client_protocol::schema::ProtocolVersion;
use agent_client_protocol::v1::Responder;
use agent_client_protocol::v1::schema::{
    AuthCapabilities, AuthenticateRequest, BooleanConfigOptionCapabilities, CancelNotification,
    ClientCapabilities, ClientSessionCapabilities, CloseSessionRequest, CompactionCapabilities,
    ContentBlock, ElicitationCapabilities, ElicitationFormCapabilities, ElicitationUrlCapabilities,
    EnvVariable, FileSystemCapabilities, HttpHeader, ImageContent, Implementation,
    InitializeRequest, LoadSessionRequest, McpServer, McpServerHttp, McpServerSse, McpServerStdio,
    NewSessionRequest, NoticeCapabilities, PlanCapabilities, PromptRequest, ReadTextFileResponse,
    RequestPermissionOutcome, RequestPermissionResponse, ResourceLink, ResumeSessionRequest,
    SelectedPermissionOutcome, SessionConfigOptionsCapabilities, SetSessionConfigOptionRequest,
    SetSessionModeRequest, SetSessionTitleRequest, TextContent, WriteTextFileResponse,
};
use agent_client_protocol::{Error, JsonRpcMessage, UntypedMessage};
use anyhow::{Result, anyhow, bail};
use serde_json::{Value, json};
use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::time::Duration;

const ELICITATION: &str = "elicitation/create";

/// `npx` may have to download the agent first.
const START: Duration = Duration::from_secs(180);

fn launch(spec: &SessionSpec) -> Launch {
    Launch {
        program: spec.agent.command.clone(),
        args: spec.agent.args.clone(),
        env: spec.agent.env.clone(),
        cwd: spec.cwd.clone(),
    }
}

/// The configured MCP servers this agent can connect to, and why others are left out.
fn mcp_servers(spec: &SessionSpec, capabilities: &Value) -> (Vec<McpServer>, Vec<String>) {
    let mut problems = Vec::new();
    let mut servers = Vec::new();
    for server in spec.servers().0 {
        let (c, name) = (&server.config, &server.name);
        let mut left_out = |why: String| {
            problems.push(format!("The MCP server {name} is left out: {why}"));
        };
        if !c.url.is_empty() {
            let kind = if c.sse { "sse" } else { "http" };
            if capabilities["mcpCapabilities"][kind] != true {
                left_out(match c.sse {
                    true => "this agent cannot use servers of the old SSE kind.".into(),
                    false => "this agent can only use servers that run on this computer.".into(),
                });
                continue;
            }
            let headers = c.headers.iter().map(|(k, v)| HttpHeader::new(k, v));
            let headers: Vec<_> = headers.collect();
            servers.push(match c.sse {
                true => McpServer::Sse(McpServerSse::new(name, &c.url).headers(headers)),
                false => McpServer::Http(McpServerHttp::new(name, &c.url).headers(headers)),
            });
        } else {
            let (command, args) = c.command_line();
            // The protocol wants a full path here.
            let found = crate::config::find_program(&c.command).is_some();
            let Some(program) = crate::config::find_program(&command).filter(|_| found) else {
                left_out(format!("the program {} was not found.", c.command));
                continue;
            };
            let env = c.env.iter().map(|(k, v)| EnvVariable::new(k, v));
            let server = McpServerStdio::new(name, program).args(args);
            servers.push(McpServer::Stdio(server.env(env.collect())));
        }
        if !c.disabled_tools.is_empty() {
            problems.push(format!(
                "The agent sees all tools of the MCP server {name}, also those in disabledTools. \
                 Only the agent itself could hide them."
            ));
        }
    }
    (servers, problems)
}

fn hello(spec: &SessionSpec) -> InitializeRequest {
    let files = FileSystemCapabilities::new()
        .read_text_file(true)
        .write_text_file(spec.mode != Mode::Ask);
    let me = Implementation::new("debil", env!("CARGO_PKG_VERSION")).title("debil".to_owned());
    let forms = ElicitationCapabilities::new()
        .form(ElicitationFormCapabilities::new())
        .url(ElicitationUrlCapabilities::new());
    let switches =
        SessionConfigOptionsCapabilities::new().boolean(BooleanConfigOptionCapabilities::new());
    let session = ClientSessionCapabilities::new()
        .compaction(CompactionCapabilities::new())
        .config_options(switches)
        .notices(NoticeCapabilities::new());
    let can = ClientCapabilities::new()
        .fs(files)
        .elicitation(forms)
        .plan(PlanCapabilities::new())
        .auth(AuthCapabilities::new().terminal(true))
        .session(session);
    InitializeRequest::new(ProtocolVersion::V1)
        .client_capabilities(can)
        .client_info(me)
}

/// How a session begins.
#[derive(Clone, Copy, PartialEq)]
enum Opening {
    New,
    /// Goes on where it was.
    Resume,
    /// The same, but the agent repeats everything first.
    Load,
}

fn opening(
    spec: &SessionSpec,
    how: Opening,
    servers: &[McpServer],
    extra: &[PathBuf],
) -> Result<UntypedMessage> {
    let id = spec.resume.clone().unwrap_or_default();
    let (cwd, servers, extra) = (spec.cwd.clone(), servers.to_vec(), extra.to_vec());
    Ok(match how {
        Opening::New => NewSessionRequest::new(cwd)
            .mcp_servers(servers)
            .additional_directories(extra)
            .to_untyped_message(),
        Opening::Resume => ResumeSessionRequest::new(id, cwd)
            .mcp_servers(servers)
            .additional_directories(extra)
            .to_untyped_message(),
        Opening::Load => LoadSessionRequest::new(id, cwd)
            .mcp_servers(servers)
            .additional_directories(extra)
            .to_untyped_message(),
    }?)
}

async fn connect(spec: &SessionSpec) -> Result<(Wire, Value)> {
    let mut wire = Wire::open(&launch(spec)).await?;
    match wire.call(hello(spec), START).await {
        Ok(info) if info["protocolVersion"].as_u64() == Some(1) => Ok((wire, info)),
        Ok(info) => {
            wire.stop().await;
            bail!(
                "{} speaks ACP version {}, only version 1 is supported",
                spec.agent.name,
                info["protocolVersion"]
            )
        }
        Err(error) => {
            let tail = wire.process.stderr_tail();
            wire.stop().await;
            bail!("{} did not start: {error}\n{tail}", spec.agent.name)
        }
    }
}

/// Starts a session to learn the models. Agents without a model option return none.
pub async fn probe(spec: &SessionSpec) -> Result<Vec<ModelInfo>> {
    let (mut wire, info) = connect(spec).await?;
    let ask = match info["agentCapabilities"]["sessionCapabilities"]["options"].is_object() {
        true => UntypedMessage::new("session/options", json!({ "cwd": spec.cwd }))?,
        false => opening(spec, Opening::New, &[], &[])?,
    };
    let result = wire.call(ask, START).await;
    wire.stop().await;
    let mut options = Options::default();
    options.read(&result?);
    Ok(options.models)
}

/// Models and modes come either from config options or from the older dedicated fields.
#[derive(Default)]
struct Options {
    models: Vec<ModelInfo>,
    model: Option<String>,
    model_option: Option<String>,
    modes: Vec<ModelInfo>,
    mode: Option<String>,
    mode_option: Option<String>,
    /// Everything else that can be set, such as how long to think.
    others: Vec<AgentOption>,
}

fn info(value: &Value, id: &str) -> Option<ModelInfo> {
    let id = value[id].as_str()?;
    Some(ModelInfo {
        id: id.into(),
        name: value["name"].as_str().unwrap_or(id).into(),
        description: value["description"].as_str().unwrap_or_default().into(),
        ..ModelInfo::default()
    })
}

impl Options {
    fn read(&mut self, response: &Value) {
        let modes = &response["modes"];
        if modes.is_object() {
            self.modes = modes["availableModes"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|m| info(m, "id"))
                .collect();
            self.mode = modes["currentModeId"].as_str().map(String::from);
        }
        let models = &response["models"];
        if models.is_object() {
            let list = models["availableModels"].as_array().into_iter().flatten();
            self.models = list.filter_map(|m| info(m, "modelId")).collect();
            self.model = models["currentModelId"].as_str().map(String::from);
        }
        self.read_config(&response["configOptions"]);
    }

    /// The list is always complete, so an option that is not in it is gone.
    fn read_config(&mut self, options: &Value) {
        let Some(options) = options.as_array() else {
            return;
        };
        self.others.clear();
        for option in options {
            let Some(id) = option["id"].as_str() else {
                continue;
            };
            let about = |values, value: String| AgentOption {
                id: id.into(),
                name: option["name"].as_str().unwrap_or(id).into(),
                description: option["description"].as_str().unwrap_or_default().into(),
                values,
                value,
            };
            if let (Some("boolean"), Some(on)) =
                (option["type"].as_str(), option["currentValue"].as_bool())
            {
                let value = |id: &str, name: &str| ModelInfo {
                    id: id.into(),
                    name: name.into(),
                    ..ModelInfo::default()
                };
                let values = vec![value("true", "On"), value("false", "Off")];
                self.others.push(about(values, on.to_string()));
                continue;
            }
            if option["type"] != "select" {
                continue;
            }
            // Values may be a flat list or grouped.
            let values = option["options"]
                .as_array()
                .into_iter()
                .flatten()
                .flat_map(|o| match o["options"].as_array() {
                    Some(group) => group.iter().collect::<Vec<_>>(),
                    None => vec![o],
                });
            let values: Vec<ModelInfo> = values.filter_map(|o| info(o, "value")).collect();
            let current = option["currentValue"].as_str().map(String::from);
            match option["category"].as_str().unwrap_or(id) {
                "mode" => {
                    (self.modes, self.mode, self.mode_option) = (values, current, Some(id.into()))
                }
                "model" => {
                    (self.models, self.model, self.model_option) =
                        (values, current, Some(id.into()))
                }
                _ => (self.others).push(about(values, current.unwrap_or_default())),
            }
        }
    }

    /// Starting mode when nobody chose one: the agent's own, unless it approves everything.
    fn prompting_mode(&self) -> Option<&ModelInfo> {
        let current = self
            .mode
            .as_deref()
            .and_then(|id| self.modes.iter().find(|m| m.id == id))?;
        if !allows_everything(current) {
            return None;
        }
        self.modes.iter().find(|m| asks(m))
    }
}

pub fn allows_everything(mode: &ModelInfo) -> bool {
    let text = format!("{} {}", mode.id, mode.name)
        .to_lowercase()
        .replace([' ', '-', '_'], "");
    [
        "allowall",
        "bypass",
        "yolo",
        "fullaccess",
        "fullauto",
        "dangerous",
        "skippermission",
        "autoapprove",
    ]
    .iter()
    .any(|word| text.contains(word))
}

fn asks(mode: &ModelInfo) -> bool {
    let text = format!("{} {}", mode.id, mode.name).to_lowercase();
    !allows_everything(mode)
        && [
            "prompt",
            "default",
            "ask before",
            "onrequest",
            "on request",
            "manual",
        ]
        .iter()
        .any(|word| text.contains(word))
}

/// Something the agent waits for a person to decide.
struct Pending {
    reply: Responder,
    about: About,
}

enum About {
    Permission {
        tool_call: Option<String>,
        /// `(option id, kind)`.
        options: Vec<(String, String)>,
    },
    /// A file that is read or written through us, with the parameters of the call.
    File { write: bool, params: Value },
    /// Questions or a page to open.
    Form { params: Value },
}

/// A call as far as the agent has told about it.
#[derive(Clone, Default)]
struct Call {
    tool: Tool,
    /// The agent gave the name, it was not made from the kind.
    is_named: bool,
    /// The raw result. That the call failed may come later than the reason for it.
    result: Value,
}

/// What a tool call said about itself besides what is shown.
#[derive(Default)]
struct Named {
    tool: Option<String>,
    paths: BTreeSet<String>,
    /// What happens to them, if it is an edit.
    change: FileChange,
}

/// A mode or model that was asked for and not confirmed yet.
struct Change {
    mode: bool,
    wanted: String,
    /// What to go back to if the agent refuses.
    old: Option<String>,
}

struct Acp {
    spec: SessionSpec,
    io: Io,
    wire: Wire,
    session: String,
    options: Options,
    sign_ins: Vec<ModelInfo>,
    /// Those that are done with a command in a terminal.
    terminal_sign_ins: HashMap<String, String>,
    /// What the agent can do with a session: `close`, `title`.
    can: Value,
    prompt_request: Option<u64>,
    /// The running message, to send it again once a person has signed in.
    prompted: Option<Prompt>,
    needs_sign_in: bool,
    /// Commands that came while something else was waited for.
    later: VecDeque<Command>,
    cancelled: bool,
    /// Set while a loaded session replays history we already have.
    muted: bool,
    takes_images: bool,
    /// Chunks carry no id of their own in most agents; a new run of chunks is a new item.
    chunk: Option<(Channel, String)>,
    chunks: u64,
    tools: HashMap<String, Call>,
    named: HashMap<String, Named>,
    requests: HashMap<String, Pending>,
    /// Files that were allowed during this turn, and whether for writing, so that nobody is
    /// asked twice.
    allowed: HashSet<(bool, PathBuf)>,
    changes: HashMap<u64, Change>,
    plans: Vec<(String, Vec<PlanEntry>)>,
    usage: Usage,
}

pub async fn run(spec: SessionSpec, io: Io, first: Prompt) -> Result<()> {
    io.send(Event::TurnStarted);
    let (wire, info) = connect(&spec).await?;
    let methods = info["authMethods"].as_array().into_iter().flatten();
    let terminal_sign_ins = methods
        .filter(|m| m["type"] == "terminal")
        .filter_map(|m| {
            Some((
                m["id"].as_str()?.to_owned(),
                sign_in_command(&spec.agent, m),
            ))
        })
        .collect();
    let mut acp = Acp {
        spec,
        io,
        wire,
        session: String::new(),
        options: Options::default(),
        sign_ins: (info["authMethods"].as_array().into_iter().flatten())
            .filter_map(|m| self::info(m, "id"))
            .collect(),
        terminal_sign_ins,
        can: info["agentCapabilities"]["sessionCapabilities"].clone(),
        prompt_request: None,
        prompted: None,
        needs_sign_in: false,
        later: VecDeque::new(),
        cancelled: false,
        muted: false,
        takes_images: info["agentCapabilities"]["promptCapabilities"]["image"] == true,
        chunk: None,
        chunks: 0,
        tools: HashMap::new(),
        named: HashMap::new(),
        requests: HashMap::new(),
        allowed: HashSet::new(),
        changes: HashMap::new(),
        plans: vec![],
        usage: Usage::default(),
    };
    let result = async {
        acp.open(&info).await?;
        acp.prompt(first);
        acp.serve().await
    }
    .await;
    if acp.can["close"].is_object() && !acp.session.is_empty() {
        // The process ends anyway, so this is only for an agent that wants to tidy up.
        let close = CloseSessionRequest::new(acp.session.clone());
        let _ = acp.wire.call(close, Duration::from_secs(1)).await;
    }
    acp.wire.stop().await;
    result
}

/// What to run in a terminal for this way to sign in.
fn sign_in_command(agent: &crate::config::Agent, method: &Value) -> String {
    let env = method["env"].as_object().into_iter().flatten();
    let env = env.filter_map(|(k, v)| Some(format!("{k}={}", quoted(v.as_str()?))));
    let args = method["args"].as_array().into_iter().flatten();
    let own = std::iter::once(&agent.command).chain(&agent.args);
    let words = own
        .map(String::as_str)
        .chain(args.filter_map(Value::as_str));
    env.chain(words.map(quoted)).collect::<Vec<_>>().join(" ")
}

fn quoted(word: &str) -> String {
    shlex::try_quote(word).map_or_else(|_| word.into(), Into::into)
}

impl Acp {
    async fn open(&mut self, info: &Value) -> Result<()> {
        let capabilities = &info["agentCapabilities"];
        let (servers, problems) = mcp_servers(&self.spec, capabilities);
        for text in problems {
            self.io.send(Event::notice(Level::Warning, text));
        }
        let mut extra = self.spec.extra.clone();
        if !extra.is_empty()
            && !capabilities["sessionCapabilities"]["additionalDirectories"].is_object()
        {
            extra.clear();
            self.io.send(Event::notice(
                Level::Warning,
                format!(
                    "{} works in one folder only, so it may refuse to use the others.",
                    self.spec.agent.name
                ),
            ));
        }
        let mut how = match &self.spec.resume {
            None => Opening::New,
            Some(_) if capabilities["sessionCapabilities"]["resume"].is_object() => Opening::Resume,
            Some(_) if capabilities["loadSession"] == true => Opening::Load,
            Some(_) => {
                self.io.send(Event::notice(
                    Level::Warning,
                    format!(
                        "{} cannot resume sessions. It does not remember the messages above.",
                        self.spec.agent.name
                    ),
                ));
                Opening::New
            }
        };
        let first = opening(&self.spec, how, &servers, &extra)?;
        let mut opened = self.call(first.clone(), START).await;
        if let Err(error) = &opened
            && error.to_string().to_lowercase().contains(AUTH_REQUIRED)
        {
            self.sign_in().await?;
            opened = self.call(first, START).await;
        }
        if self.cancelled {
            opened?;
            bail!("stopped");
        }
        if let Err(error) = &opened
            && how != Opening::New
        {
            self.io
                .send(Event::notice(Level::Warning, format!("{LOST} ({error})")));
            how = Opening::New;
            let fresh = opening(&self.spec, how, &servers, &extra)?;
            opened = self.call(fresh, START).await;
        }
        let opened = opened?;
        if how == Opening::Load {
            // The replay arrived before the response. Only the state after it matters.
            self.muted = true;
            while let Some(message) = self.wire.take_buffered() {
                self.message(message);
            }
            self.muted = false;
            self.chunk = None;
        }
        self.session = opened["sessionId"]
            .as_str()
            .or(self.spec.resume.as_deref())
            .unwrap_or_default()
            .into();
        if self.session.is_empty() {
            bail!("{} returned no session id", self.spec.agent.name);
        }
        self.io.send(Event::ProviderSession {
            id: self.session.clone(),
        });
        self.options.read(&opened);

        if let Some(model) = self
            .spec
            .model
            .clone()
            .filter(|m| self.options.model.as_ref() != Some(m))
        {
            self.set_model(&model);
        }
        let wanted = self
            .spec
            .agent_mode
            .clone()
            .or_else(|| self.options.prompting_mode().map(|m| m.id.clone()));
        if let Some(mode) = wanted.filter(|m| self.options.mode.as_ref() != Some(m)) {
            self.set_mode(&mode);
        }
        for (id, value) in self.spec.agent_options.clone() {
            let known = |o: &AgentOption| o.id == id && o.value != value;
            if self.options.others.iter().any(known) {
                self.set_option(&id, &value);
            }
        }
        self.report_options();
        Ok(())
    }

    /// Sends a request and waits for its response. The agent may ask something before it gives
    /// one, for example while it signs in.
    async fn call(&mut self, message: impl JsonRpcMessage, timeout: Duration) -> Result<Value> {
        let method = message.method().to_owned();
        let wanted = self.wire.request(message);
        loop {
            let wait = tokio::time::sleep(timeout);
            tokio::select! {
                command = self.io.commands.recv() => match command {
                    Some(Command::Answer { request, answer }) => self.answer(&request, answer),
                    Some(Command::Interrupt) => {
                        self.cancelled = true;
                        self.cancel_requests();
                        bail!("stopped");
                    }
                    None | Some(Command::Shutdown) => {
                        self.later.push_front(Command::Shutdown);
                        bail!("stopped");
                    }
                    Some(command) => self.later.push_back(command),
                },
                message = self.wire.receive() => match message {
                    Some(Message::Response { id, result }) if id == wanted => {
                        return result.map_err(|e| anyhow!(e));
                    }
                    Some(Message::Request { method, params, reply }) if method == ELICITATION => {
                        self.request(*reply, &method, &params);
                    }
                    Some(message) => self.wire.keep(message),
                    None => bail!("connection closed"),
                },
                // A person may take their time.
                _ = wait, if self.requests.is_empty() => {
                    bail!("no answer to “{method}” within {}s", timeout.as_secs())
                }
            }
        }
    }

    async fn sign_in(&mut self) -> Result<()> {
        let methods = self.sign_ins.clone();
        let name = &self.spec.agent.name;
        if methods.is_empty() {
            bail!(
                "{name} needs you to sign in. Run `{}` in a terminal to do that.",
                self.spec.agent.command
            );
        }
        let title = format!("Sign in to {name}");
        let reason = format!("{name} handles this itself and may open your browser.");
        let ways = methods.iter().map(|m| Choice {
            id: m.id.clone(),
            label: m.name.clone(),
            allows: true,
        });
        let kind = RequestKind::Other {
            subject: String::new(),
            detail: String::new(),
        };
        let method = self
            .choose(title.clone(), reason, kind, ways.collect())
            .await?;
        if let Some(command) = self.terminal_sign_ins.get(&method).cloned() {
            let reason = "Run this in a terminal, and come back when it is done.".into();
            let kind = RequestKind::Command {
                command,
                cwd: self.spec.cwd.display().to_string(),
                editable: false,
            };
            let done = Choice {
                id: "done".into(),
                label: "I have signed in".into(),
                allows: true,
            };
            return self.choose(title, reason, kind, vec![done]).await.map(drop);
        }
        let result = self
            .call(AuthenticateRequest::new(method), Duration::from_secs(300))
            .await;
        result.map(drop).map_err(|e| anyhow!("sign-in failed: {e}"))
    }

    /// Lets a person pick one of the ways to sign in. Whatever else they do has to wait.
    async fn choose(
        &mut self,
        title: String,
        reason: String,
        kind: RequestKind,
        mut options: Vec<Choice>,
    ) -> Result<String> {
        let id = Request::SIGN_IN.to_string();
        options.push(Choice {
            id: String::new(),
            label: "Cancel".into(),
            allows: false,
        });
        self.io.send(Event::Request(Request {
            id: id.clone(),
            item: None,
            title,
            reason,
            kind,
            options,
            must_ask: false,
        }));
        let picked = loop {
            match self.io.commands.recv().await {
                Some(Command::Answer { request, answer }) if request == id => match answer {
                    Answer::Option(picked) if !picked.is_empty() => break picked,
                    _ => {
                        self.io.send(Event::RequestClosed { id });
                        bail!("Sign-in was cancelled");
                    }
                },
                Some(Command::Interrupt) => {
                    self.cancelled = true;
                    self.io.send(Event::RequestClosed { id });
                    bail!("Sign-in was cancelled")
                }
                None | Some(Command::Shutdown) => {
                    self.later.push_front(Command::Shutdown);
                    bail!("Sign-in was cancelled")
                }
                Some(command) => self.later.push_back(command),
            }
        };
        self.io.send(Event::RequestClosed { id });
        Ok(picked)
    }

    fn report_options(&self) {
        let options = &self.options;
        if !options.models.is_empty() {
            self.io.send(Event::Models {
                models: options.models.clone(),
                current: options.model.clone(),
            });
        }
        if !options.modes.is_empty() {
            self.io.send(Event::AgentModes {
                modes: options.modes.clone(),
                current: options.mode.clone(),
            });
        }
        self.io.send(Event::AgentOptions {
            options: options.others.clone(),
        });
    }

    fn set_config(&mut self, option: &str, value: &str) -> u64 {
        let (session, option) = (self.session.clone(), option.to_owned());
        self.wire
            .request(SetSessionConfigOptionRequest::new(session, option, value))
    }

    /// The answer has the new state of all options.
    fn set_option(&mut self, id: &str, value: &str) {
        let Some(option) = self.options.others.iter().find(|o| o.id == id) else {
            return;
        };
        if !option.is_switch() {
            self.set_config(id, value);
            return;
        }
        let params = json!({ "sessionId": self.session, "configId": id, "type": "boolean", "value": value == "true" });
        match UntypedMessage::new("session/set_config_option", params) {
            Ok(message) => drop(self.wire.request(message)),
            Err(error) => log::warn!("{error}"),
        }
    }

    fn set_mode(&mut self, mode: &str) {
        let request = match self.options.mode_option.clone() {
            Some(option) => self.set_config(&option, mode),
            None => {
                let session = self.session.clone();
                self.wire
                    .request(SetSessionModeRequest::new(session, mode.to_owned()))
            }
        };
        let old = self.options.mode.replace(mode.into());
        self.changes.insert(
            request,
            Change {
                mode: true,
                wanted: mode.into(),
                old,
            },
        );
    }

    fn set_model(&mut self, model: &str) {
        let request = match self.options.model_option.clone() {
            Some(option) => self.set_config(&option, model),
            None => {
                // From before models were a config option, so the SDK does not have it.
                let params = json!({ "sessionId": self.session, "modelId": model });
                match UntypedMessage::new("session/set_model", params) {
                    Ok(message) => self.wire.request(message),
                    Err(error) => return log::warn!("{error}"),
                }
            }
        };
        let old = self.options.model.replace(model.into());
        self.changes.insert(
            request,
            Change {
                mode: false,
                wanted: model.into(),
                old,
            },
        );
    }

    fn prompt(&mut self, prompt: Prompt) {
        self.cancelled = false;
        self.chunk = None;
        self.prompted = Some(prompt.clone());
        let files = mentions(&prompt.text, &self.spec.cwd);
        let mut blocks = vec![ContentBlock::Text(TextContent::new(prompt.text))];
        blocks.extend(files);
        if !prompt.images.is_empty() && !self.takes_images {
            self.io.send(Event::notice(
                Level::Warning,
                "This agent does not accept pictures, so only the text was sent.",
            ));
        } else {
            blocks.extend(
                super::load_images(&prompt.images, &self.io)
                    .into_iter()
                    .map(|(mime, data)| ContentBlock::Image(ImageContent::new(data, mime))),
            );
        }
        let prompt = PromptRequest::new(self.session.clone(), blocks);
        self.prompt_request = Some(self.wire.request(prompt));
    }

    async fn serve(&mut self) -> Result<()> {
        loop {
            if std::mem::take(&mut self.needs_sign_in)
                && let Some(prompt) = self.prompted.take()
            {
                match self.sign_in().await {
                    Ok(()) => {
                        self.prompt(prompt);
                        // Once is enough, or this would never end.
                        self.prompted = None;
                    }
                    Err(error) => self.finish(Err(format!("{error:#}"))),
                }
            }
            match self.later.pop_front() {
                Some(Command::Shutdown) => return Ok(()),
                Some(command) => {
                    self.command(command);
                    continue;
                }
                None => {}
            }
            tokio::select! {
                command = self.io.commands.recv() => match command {
                    None | Some(Command::Shutdown) => return Ok(()),
                    Some(command) => self.command(command),
                },
                message = self.wire.next() => match message {
                    Some(message) => self.message(message),
                    None => bail!("{}", self.wire.process.exit_message(&self.spec.agent.name).await),
                },
            }
        }
    }

    fn command(&mut self, command: Command) {
        match command {
            Command::Prompt(text) => {
                self.io.send(Event::TurnStarted);
                self.prompt(text);
            }
            // The protocol has no way to add to a running turn, so the app queues instead.
            Command::Steer(prompt) => self.command(Command::Prompt(prompt)),
            Command::Interrupt if self.prompt_request.is_some() => {
                self.cancelled = true;
                self.wire
                    .notify(CancelNotification::new(self.session.clone()));
                self.cancel_requests();
                self.end_tools(ToolStatus::Stopped);
            }
            Command::Answer { request, answer } => self.answer(&request, answer),
            Command::SetAgentMode(mode) => {
                self.set_mode(&mode);
                self.report_options();
            }
            Command::SetModel(model) => self.set_model(&model),
            Command::SetAgentOption { id, value } => self.set_option(&id, &value),
            Command::SetTitle(title) if self.can["title"].is_object() => {
                (self.wire).request(SetSessionTitleRequest::new(self.session.clone(), title));
            }
            _ => {}
        }
    }

    /// The protocol requires an answer to every open permission request after a cancel.
    fn cancel_requests(&mut self) {
        for (id, Pending { reply, about }) in std::mem::take(&mut self.requests) {
            match about {
                About::Permission { .. } => decided(reply, None),
                About::Form { .. } => sent(reply.respond(json!({ "action": "cancel" }))),
                About::File { .. } => refused(reply, anyhow!("the person stopped the turn")),
            }
            self.io.send(Event::RequestClosed { id });
        }
    }

    /// The agent no longer wants to know.
    fn withdraw(&mut self, id: &str) {
        if let Some(Pending { reply, .. }) = self.requests.remove(id) {
            sent(reply.respond_with_error(Error::new(-32800, "Request cancelled")));
            self.io.send(Event::RequestClosed { id: id.into() });
        }
    }

    /// Shows how the calls ended that nothing was heard of.
    fn end_tools(&mut self, status: ToolStatus) {
        for (id, call) in &mut self.tools {
            if call.tool.status == ToolStatus::Running {
                call.tool.status = status;
                tell_result(call, true);
                let item = Event::item(id, Body::Tool(shown(call)));
                self.io.send(item);
            }
        }
    }

    fn message(&mut self, message: Message) {
        match message {
            Message::Notification { method, params } => {
                let ours = self.session.is_empty() || params["sessionId"] == self.session.as_str();
                if method == "session/update" && ours {
                    self.update(&params["update"]);
                }
                if method == "$/cancel_request" {
                    self.withdraw(&params["requestId"].to_string());
                }
            }
            Message::Request {
                method,
                params,
                reply,
            } => self.request(*reply, &method, &params),
            Message::Response { id, result } if Some(id) == self.prompt_request => {
                self.prompt_request = None;
                let refused = |e: &String| e.to_lowercase().contains(AUTH_REQUIRED);
                match self.prompted.is_some() && !self.cancelled {
                    true if result.as_ref().is_err_and(refused) => self.needs_sign_in = true,
                    _ => self.finish(result),
                }
            }
            Message::Response {
                id,
                result: Ok(value),
            } => {
                self.changes.remove(&id);
                if value["configOptions"].is_array() {
                    self.options.read_config(&value["configOptions"]);
                    self.report_options();
                }
            }
            Message::Response {
                id,
                result: Err(error),
            } => {
                // The buttons show what is really in effect.
                if let Some(change) = self.changes.remove(&id) {
                    self.undo(change);
                }
                self.io.send(Event::notice(
                    Level::Warning,
                    format!("{} refused a change: {error}", self.spec.agent.name),
                ));
            }
        }
    }

    fn undo(&mut self, change: Change) {
        // Another one may have been chosen since, which must not go back to this one.
        let mut newer = self.changes.values_mut();
        let next = newer
            .find(|c| c.mode == change.mode && c.old.as_ref() == Some(&change.wanted))
            .map(|c| &mut c.old);
        let now = match change.mode {
            true => &mut self.options.mode,
            false => &mut self.options.model,
        };
        if let Some(next) = next {
            *next = change.old;
        } else if now.as_ref() == Some(&change.wanted) {
            *now = change.old;
            if !change.mode {
                self.io.send(Event::ModelRefused {
                    current: self.options.model.clone(),
                });
            }
        }
        self.report_options();
    }

    fn finish(&mut self, result: Result<Value, String>) {
        self.chunk = None;
        self.prompted = None;
        self.cancel_requests();
        self.named.clear();
        self.allowed.clear();
        self.end_tools(match &result {
            _ if self.cancelled => ToolStatus::Stopped,
            Err(_) => ToolStatus::Failed,
            Ok(_) => ToolStatus::Done,
        });
        self.tools.clear();
        let end = match result {
            Err(_) if self.cancelled => TurnEnd::Interrupted,
            Err(error) => TurnEnd::Failed(error),
            Ok(value) => match value["stopReason"].as_str() {
                Some("cancelled") => TurnEnd::Interrupted,
                Some("refusal") => TurnEnd::Failed("The model refused to continue.".into()),
                Some("max_tokens") => TurnEnd::Failed("The model reached its output limit.".into()),
                Some("max_turn_requests") => {
                    TurnEnd::Failed("The agent reached its step limit for one turn.".into())
                }
                _ => TurnEnd::Completed,
            },
        };
        self.io.send(Event::TurnEnded { end });
    }

    /// Puts a picture of the agent beside its conversation, so that it can be shown later too.
    fn keep_picture(&self, content: &Value) -> Result<PathBuf> {
        use base64::Engine as _;
        use sha2::Digest as _;
        let data = content["data"].as_str().unwrap_or_default();
        let bytes = base64::engine::general_purpose::STANDARD.decode(data)?;
        let kind = match content["mimeType"].as_str().unwrap_or_default() {
            "image/jpeg" => "jpg",
            "image/gif" => "gif",
            "image/webp" => "webp",
            "image/svg+xml" => "svg",
            _ => "png",
        };
        let digest = sha2::Sha256::digest(&bytes);
        let name: String = digest[..8].iter().map(|b| format!("{b:02x}")).collect();
        let folder = self.spec.context_file.with_file_name("pictures");
        std::fs::create_dir_all(&folder)?;
        let path = folder.join(format!("{name}.{kind}"));
        std::fs::write(&path, bytes)?;
        Ok(path)
    }

    fn text_chunk(&mut self, channel: Channel, update: &Value) {
        let content = &update["content"];
        let text = match content["type"].as_str() {
            Some("text") => content["text"].as_str().unwrap_or_default().to_owned(),
            Some("resource_link") => {
                let uri = content["uri"].as_str().unwrap_or_default();
                let name = content["title"].as_str().or(content["name"].as_str());
                match name.filter(|n| !n.is_empty() && !n.contains(['[', ']'])) {
                    Some(name) => format!("[{name}](<{uri}>)"),
                    None => uri.to_owned(),
                }
            }
            Some("resource") if content["resource"]["text"].is_string() => {
                let text = content["resource"]["text"].as_str().unwrap_or_default();
                let uri = content["resource"]["uri"].as_str().unwrap_or_default();
                format!("\n{uri}\n````\n{text}\n````\n")
            }
            Some("image") => match self.keep_picture(content) {
                Ok(path) => format!("\n![picture](<{}>)\n", path.display()),
                Err(error) => format!("[a picture that could not be saved: {error:#}]"),
            },
            Some(other) => format!("[{other}]"),
            None => return,
        };
        let id = match (&self.chunk, update["messageId"].as_str()) {
            (_, Some(id)) => format!("{id}:{channel:?}"),
            (Some((open, id)), None) if *open == channel => id.clone(),
            _ => {
                self.chunks += 1;
                format!("{}:{}:{}", self.session, crate::store::now(), self.chunks)
            }
        };
        self.chunk = Some((channel, id.clone()));
        if !text.is_empty() {
            self.io.send(Event::Delta { id, channel, text });
        }
    }

    fn update(&mut self, update: &Value) {
        let kind = update["sessionUpdate"].as_str().unwrap_or_default();
        // The conversation is there already. What the agent can do and is set to is news.
        let state = matches!(
            kind,
            "available_commands_update"
                | "current_mode_update"
                | "config_option_update"
                | "session_info_update"
                | "usage_update"
        );
        if self.muted && !state {
            return;
        }
        match kind {
            "agent_message_chunk" => self.text_chunk(Channel::Assistant, update),
            "agent_thought_chunk" => self.text_chunk(Channel::Thought, update),
            "tool_call" | "tool_call_update" => {
                self.chunk = None;
                let Some(id) = update["toolCallId"].as_str() else {
                    return;
                };
                let mut call = self.tools.remove(id).unwrap_or_default();
                merge_tool(&mut call, update, &self.spec.cwd);
                self.name(id, update);
                self.io.send(Event::item(id, Body::Tool(shown(&call))));
                self.tools.insert(id.into(), call);
            }
            "plan" => self.plan("", Some(plan_entries(&update["entries"]))),
            "plan_update" => {
                let plan = &update["plan"];
                let id = plan["planId"].as_str().unwrap_or_default();
                match plan["type"].as_str() {
                    Some("items") => self.plan(id, Some(plan_entries(&plan["entries"]))),
                    Some("markdown") => {
                        self.plan(id, None);
                        let text = plan["content"].as_str().unwrap_or_default().into();
                        let id = format!("plan-{}-{id}", self.session);
                        self.io.send(Event::item(id, Body::Assistant { text }));
                    }
                    _ => {}
                }
            }
            "plan_removed" => self.plan(update["planId"].as_str().unwrap_or_default(), None),
            "compaction_update" => {
                let id = update["compactionId"].as_str().unwrap_or_default();
                let (level, text) = match update["status"].as_str() {
                    Some("completed") => (Level::Info, "Conversation compacted".to_owned()),
                    Some("cancelled") => (Level::Info, "Compacting was stopped".into()),
                    Some("failed") => {
                        let error = update["error"].as_str().unwrap_or("no reason given");
                        let text = format!("The conversation could not be compacted: {error}");
                        (Level::Warning, text)
                    }
                    _ => (Level::Info, "Compacting the conversation…".into()),
                };
                let id = format!("compaction-{}-{id}", self.session);
                self.io.send(Event::item(id, Body::Notice { level, text }));
            }
            "available_commands_update" => {
                let list = update["availableCommands"].as_array().into_iter().flatten();
                let commands = list.filter_map(|c| info(c, "name")).collect();
                self.io.send(Event::Commands { commands });
            }
            "current_mode_update" => {
                self.options.mode = update["currentModeId"].as_str().map(String::from);
                self.report_options();
            }
            "config_option_update" => {
                self.options.read_config(&update["configOptions"]);
                self.report_options();
            }
            "session_info_update" => {
                if let Some(title) = update["title"].as_str() {
                    self.io.send(Event::Title { text: title.into() });
                }
            }
            "usage_update" => {
                self.usage.context = update["used"].as_u64().unwrap_or(0);
                self.usage.window = update["size"].as_u64().unwrap_or(0);
                if update["cost"]["currency"] == "USD" {
                    self.usage.cost = update["cost"]["amount"].as_f64();
                }
                self.io.send(Event::Usage(self.usage));
            }
            "notice" => {
                let level = match update["severity"].as_str() {
                    Some("warning") => Level::Warning,
                    Some("error") => Level::Error,
                    _ => Level::Info,
                };
                let text = [&update["title"], &update["description"]];
                let text: Vec<&str> = text.into_iter().filter_map(Value::as_str).collect();
                self.io.send(Event::notice(level, text.join("\n")));
            }
            _ => {}
        }
    }

    /// Replaces the steps of one plan. The panel shows those of all.
    fn plan(&mut self, id: &str, entries: Option<Vec<PlanEntry>>) {
        let place = self.plans.iter().position(|(known, _)| known == id);
        match (place, entries) {
            (Some(place), Some(entries)) => self.plans[place].1 = entries,
            (None, Some(entries)) => self.plans.push((id.into(), entries)),
            (Some(place), None) => drop(self.plans.remove(place)),
            (None, None) => return,
        }
        let all = self.plans.iter().flat_map(|(_, entries)| entries.clone());
        self.io.send(Event::Plan {
            entries: all.collect(),
        });
    }

    fn name(&mut self, id: &str, call: &Value) {
        let named = self.named.entry(id.into()).or_default();
        named.paths.extend(named_paths(call));
        if let Some(tool) = call["name"].as_str() {
            named.tool = Some(tool.into());
        }
        if let Some(kind) = call["kind"].as_str() {
            named.change = match kind {
                "delete" => FileChange::Delete,
                "move" => FileChange::Move,
                _ => FileChange::Edit,
            };
        }
    }

    fn request(&mut self, reply: Responder, method: &str, params: &Value) {
        match method {
            "fs/write_text_file" if self.spec.mode == Mode::Ask => {
                refused(reply, anyhow!("this session is read-only right now"))
            }
            "session/request_permission" => self.permission(reply, params),
            "fs/read_text_file" => self.file(reply, params, false),
            "fs/write_text_file" => self.file(reply, params, true),
            ELICITATION => self.form(reply, params),
            _ => {
                self.io.send(Event::Status {
                    text: format!(
                        "{} asked for `{method}`, which is not supported",
                        self.spec.agent.name
                    ),
                });
                sent(reply.respond_with_error(Error::method_not_found()));
            }
        }
    }

    fn form(&mut self, reply: Responder, params: &Value) {
        if self.cancelled {
            return sent(reply.respond(json!({ "action": "cancel" })));
        }
        let (title, reason, kind) = crate::form::request(&self.spec.agent.name, params);
        let item = params["toolCallId"].as_str().map(String::from);
        let about = About::Form {
            params: params.clone(),
        };
        self.ask(reply, about, item, title, reason, kind, vec![]);
    }

    #[allow(clippy::too_many_arguments)]
    fn ask(
        &mut self,
        reply: Responder,
        about: About,
        item: Option<String>,
        title: String,
        reason: String,
        kind: RequestKind,
        options: Vec<Choice>,
    ) {
        let id = serde_json::to_string(reply.raw_id()).unwrap_or_default();
        self.requests.insert(id.clone(), Pending { reply, about });
        self.io.send(Event::Request(Request {
            id,
            item,
            title,
            reason,
            kind,
            options,
            must_ask: false,
        }));
    }

    fn effect(&self, subject: &Subject) -> Option<Effect> {
        self.spec.rule(subject)
    }

    /// Reads or writes a file for the agent, after asking if a rule wants that or if the file
    /// decides what runs or what is allowed.
    fn file(&mut self, reply: Responder, params: &Value, write: bool) {
        let (path, effect) = match self.checked_path(params, write) {
            Ok(checked) => checked,
            Err(error) => return refused(reply, error),
        };
        let everything = |id: &String| {
            let mode = self.options.modes.iter().find(|m| m.id == *id);
            mode.is_some_and(allows_everything)
        };
        let governs =
            write && self.governs(&path) && !self.options.mode.as_ref().is_some_and(everything);
        let ask = match effect {
            Some(Effect::Ask) => true,
            Some(_) => false,
            None => governs,
        };
        if !ask || self.allowed.contains(&(write, path.clone())) {
            return self.do_file(reply, params, write);
        }
        if self.cancelled {
            return refused(reply, anyhow!("the person stopped the turn"));
        }
        let shown = display_path(&path.display().to_string(), &self.spec.cwd);
        let (title, kind) = match write {
            true => {
                let old = std::fs::read_to_string(&path).ok();
                let diff = file_diff(&shown, old.as_deref(), params["content"].as_str());
                let paths = vec![path.display().to_string()];
                (format!("Edit {shown}?"), RequestKind::Edit { paths, diff, changes: vec![] })
            }
            false => {
                let path = path.display().to_string();
                (format!("Read {shown}?"), RequestKind::Read { path })
            }
        };
        let reason = match effect {
            Some(_) => "A rule asks for confirmation.",
            None => "This file can decide what runs on this computer or what agents may do.",
        };
        let about = About::File {
            write,
            params: params.clone(),
        };
        self.ask(reply, about, None, title, reason.into(), kind, vec![]);
    }

    /// Hooks, and the settings of git, editors, agents and MCP servers.
    fn governs(&self, path: &Path) -> bool {
        let root = crate::rules::resolve(&self.spec.cwd, &self.spec.cwd);
        let path = path.strip_prefix(&root).unwrap_or(path);
        path.iter().any(|part| {
            let folders = [
                ".git",
                ".husky",
                ".vscode",
                ".claude",
                ".codex",
                ".cursor",
                ".debil",
                ".windsurf",
            ];
            folders.iter().any(|f| part == *f) || part == ".mcp.json"
        })
    }

    fn do_file(&self, reply: Responder, params: &Value, write: bool) {
        // Looked up again, since time may have passed.
        let done = self
            .checked_path(params, write)
            .and_then(|(path, _)| match write {
                true => write_file(&path, params),
                false => read_file(&path, params),
            });
        match done {
            Ok(value) => sent(reply.respond(value)),
            Err(error) => refused(reply, error),
        }
    }

    /// The file a request is about, with links followed, so that what was checked is what
    /// gets opened.
    fn checked_path(&self, params: &Value, write: bool) -> Result<(PathBuf, Option<Effect>)> {
        let named = params["path"]
            .as_str()
            .ok_or_else(|| anyhow!("missing path"))?;
        let path = crate::rules::resolve(&self.spec.cwd, Path::new(named));
        if !self.spec.inside(&path) {
            bail!("{} is outside the workspace", path.display());
        }
        let effect = self.spec.rule(&match write {
            true => Subject::Edit(vec![path.clone()]),
            false => Subject::Read(path.clone()),
        });
        if effect == Some(Effect::Deny) {
            bail!("a rule set by the user forbids {}", path.display());
        }
        if write {
            crate::rules::reaches(&self.spec.cwd, Path::new(named), &path)?;
        }
        Ok((path, effect))
    }

    fn permission(&mut self, reply: Responder, params: &Value) {
        if self.cancelled || self.muted {
            decided(reply, None);
            return;
        }
        let call = &params["toolCall"];
        let item = call["toolCallId"].as_str().map(String::from);
        let mut known = item
            .as_ref()
            .and_then(|i| self.tools.get(i))
            .cloned()
            .unwrap_or_default();
        merge_tool(&mut known, call, &self.spec.cwd);
        if let Some(item) = &item {
            // The request often says more than the call did, such as the command.
            self.io.send(Event::item(item, Body::Tool(shown(&known))));
            self.tools.insert(item.clone(), known.clone());
        }
        let tool = known.tool;
        // The request may leave out what the call has already told.
        let key = item.clone().unwrap_or_default();
        self.name(&key, call);
        let named = &self.named[&key];
        let (name, change) = (named.tool.clone(), named.change);
        let mut paths = Vec::from_iter(named.paths.clone());
        if item.is_none() {
            self.named.remove(&key);
        }
        let offered = params["options"].as_array().into_iter().flatten();
        let mut options: Vec<(String, String, String)> = offered
            .filter_map(|o| {
                let id = o["optionId"].as_str()?;
                Some((
                    id.into(),
                    o["kind"].as_str().unwrap_or_default().into(),
                    clipped(o["name"].as_str().unwrap_or(id), 300),
                ))
            })
            .collect();
        safest_first(&mut options);
        let count = |kind: &str| options.iter().filter(|o| o.1 == kind).count();
        let mut reason = String::new();
        // What the title seems to say. A title is not enough to allow anything.
        let mut hint = None;
        let mut site = None;
        let detail = match tool.input.is_null() {
            true => tool.output.clone(),
            false => serde_json::to_string_pretty(&tool.input).unwrap_or_default(),
        };
        let raw = detail.clone();
        if matches!(tool.tool, ToolKind::Read | ToolKind::Search) && !paths.is_empty() {
            let more = besides_files(&tool.input, &paths, &Value::Null, "", &self.spec.cwd);
            if !more.is_empty() {
                reason = format!("It also asks for {more}");
            }
        }
        let kind = match tool.tool {
            ToolKind::Execute if command_text(&tool.input).is_none() => {
                hint = Some(Subject::Exec(tool.title.trim_matches('`').into()));
                reason = format!(
                    "{} did not say clearly which command it wants to run.",
                    self.spec.agent.name
                );
                RequestKind::Other {
                    subject: String::new(),
                    detail: [tool.title.as_str(), detail.as_str()]
                        .join("\n")
                        .trim()
                        .into(),
                }
            }
            ToolKind::Execute => {
                let more = besides_command(&tool.input);
                if !more.is_empty() {
                    reason = format!("It also asks for {more}");
                }
                RequestKind::Command {
                    command: command_text(&tool.input).unwrap_or_default(),
                    cwd: tool.input["cwd"]
                        .as_str()
                        .map(String::from)
                        .unwrap_or_else(|| self.spec.cwd.display().to_string()),
                    editable: false,
                }
            }
            ToolKind::Edit => {
                let paths = std::mem::take(&mut paths);
                let name = &self.spec.agent.name;
                if paths.is_empty() {
                    reason = format!("{name} did not say which files it wants to change.");
                }
                let more = besides_files(&tool.input, &paths, &call["content"], &tool.diff, &self.spec.cwd);
                if tool.diff.is_empty() {
                    reason = format!("{reason} {name} did not show the change. {more}").trim().into();
                } else if !more.is_empty() {
                    reason = format!("{reason} It also asks for {more}").trim().into();
                }
                RequestKind::Edit {
                    changes: vec![change; paths.len()],
                    paths,
                    diff: tool.diff.clone(),
                }
            }
            ToolKind::Read | ToolKind::Search if paths.len() == 1 => RequestKind::Read {
                path: paths.remove(0),
            },
            ToolKind::Read | ToolKind::Search if !paths.is_empty() => RequestKind::Other {
                subject: String::new(),
                detail: paths.join("\n"),
            },
            ToolKind::Fetch => {
                let url = ["url", "uri"]
                    .iter()
                    .find_map(|key| tool.input[key].as_str());
                let host = url.and_then(host_of);
                site.clone_from(&host);
                // What is sent along must not be hidden.
                let bare = tool.input.as_object().is_some_and(|o| o.len() == 1);
                let detail = url.filter(|_| bare).map_or(detail, String::from);
                let seen = tool.title.split_whitespace().find_map(host_of);
                hint = seen.map(|host| Subject::Tool(format!("WebFetch {host}")));
                RequestKind::Other {
                    // The same words as for the other agents, which `Fetch(host)` looks for.
                    subject: host.map_or(String::new(), |host| format!("WebFetch {host}")),
                    detail,
                }
            }
            _ => RequestKind::Other {
                subject: name.unwrap_or_default(),
                detail,
            },
        };
        // A call about files or a page that also has a command: rules about files and pages can
        // refuse it, but not allow it, and the person sees all of it.
        let commands = commands_in(&tool.input);
        let is_verb = |command: &String| EDITOR.contains(&command.as_str());
        let is_mixed = !matches!(tool.tool, ToolKind::Execute | ToolKind::Other) && !commands.iter().all(is_verb);
        let own = Subject::of_kind(&kind).filter(|_| is_mixed);
        let kind = match kind {
            kind if !is_mixed => kind,
            // Still an edit, which a session that is read-only refuses. No rule allows one without paths.
            RequestKind::Edit { paths, diff, .. } => {
                if !paths.is_empty() {
                    reason = format!("It is about {}. {reason}", clipped(&paths.join(", "), 1000));
                }
                RequestKind::Edit { paths: vec![], diff, changes: vec![] }
            }
            kind => {
                site = None;
                let about = match kind {
                    RequestKind::Read { path } => path,
                    RequestKind::Other { detail, .. } => detail,
                    _ => String::new(),
                };
                let detail = if about.contains(&raw) { about } else { [about, raw].join("\n") };
                RequestKind::Other { subject: String::new(), detail: detail.trim().into() }
            }
        };
        // For several files each counts for itself.
        let each: Vec<_> = (paths.iter())
            .filter(|_| matches!(tool.tool, ToolKind::Read | ToolKind::Search))
            .map(|path| self.effect(&Subject::Read(path.into())))
            .collect();
        let commands = commands.into_iter().filter(|_| tool.tool == ToolKind::Execute).map(Subject::Exec);
        let mut hints = hint.into_iter().chain(own).chain(commands);
        let is_denied = hints.any(|subject| self.effect(&subject) == Some(Effect::Deny));
        let ruled = if each.contains(&Some(Effect::Deny)) || is_denied {
            Some(Answer::Deny { feedback: None })
        } else if !is_mixed && !each.is_empty() && each.iter().all(|e| *e == Some(Effect::Allow)) {
            Some(Answer::Allow { command: None })
        } else {
            None
        };
        // Plain yes/no is covered by our own buttons. Anything richer shows the agent's, and so
        // does a lasting permission that no rule of ours can describe.
        let vague = matches!(&kind, RequestKind::Other { subject, .. } if subject.is_empty());
        let plain = count("allow_once") == 1
            && count("reject_once") + count("reject_always") >= 1
            && count("allow_always") <= usize::from(!vague);
        let title = match &kind {
            RequestKind::Command { .. } => "Run this command?".into(),
            RequestKind::Edit { .. } if change == FileChange::Delete => "Delete these files?".into(),
            RequestKind::Edit { .. } => "Apply these edits?".into(),
            RequestKind::Read { path } => {
                format!("Read {}?", display_path(path, &self.spec.cwd))
            }
            _ if tool.tool == ToolKind::Execute => "Run this command?".into(),
            _ if !paths.is_empty() && tool.tool == ToolKind::Read && !is_mixed => "Read these files?".into(),
            _ if let Some(site) = &site => format!("Read a page from {site}?"),
            _ => format!(
                "Allow {}?",
                if tool.title.is_empty() {
                    &tool.name
                } else {
                    &tool.title
                }
            ),
        };
        let about = About::Permission {
            tool_call: item.clone(),
            options: options.iter().map(|o| (o.0.clone(), o.1.clone())).collect(),
        };
        if let Some(answer) = ruled {
            let word = match answer {
                Answer::Allow { .. } => "Allowed",
                _ => "Denied",
            };
            let text = format!("{word} by rule: {title}");
            self.io.send(Event::Status { text });
            let key = serde_json::to_string(reply.raw_id()).unwrap_or_default();
            self.requests.insert(key.clone(), Pending { reply, about });
            return self.answer(&key, answer);
        }
        let options = options.into_iter().filter(|_| !plain);
        let options = options.map(|(id, kind, label)| Choice {
            id,
            label,
            allows: !kind.starts_with("reject"),
        });
        self.ask(reply, about, item, title, reason, kind, options.collect());
    }

    fn answer(&mut self, key: &str, answer: Answer) {
        let Some(Pending { reply, about }) = self.requests.remove(key) else {
            return;
        };
        self.io.send(Event::RequestClosed { id: key.into() });
        let (tool_call, options) = match about {
            About::Permission { tool_call, options } => (tool_call, options),
            About::Form { params } => {
                return sent(reply.respond(crate::form::result(&params, &answer)));
            }
            About::File { write, params } => {
                return match answer {
                    Answer::Allow { .. } => {
                        if let Ok((path, _)) = self.checked_path(&params, write) {
                            self.allowed.insert((write, path));
                        }
                        self.do_file(reply, &params, write)
                    }
                    Answer::Deny {
                        feedback: Some(text),
                    } => refused(reply, anyhow!("the user declined this and said: {text}")),
                    _ => refused(reply, anyhow!("the user declined this")),
                };
            }
        };
        let of_kind = |kinds: &[&str]| {
            kinds
                .iter()
                .find_map(|k| options.iter().find(|o| o.1 == *k))
                .map(|o| o.0.clone())
        };
        let chosen = match answer {
            Answer::Allow { .. } => of_kind(&["allow_once", "allow_always"]),
            Answer::Deny { .. } | Answer::Questions(_) => {
                of_kind(&["reject_once", "reject_always"])
            }
            Answer::Option(id) => Some(id),
        };
        let refused = chosen.as_ref().is_none_or(|c| {
            options
                .iter()
                .any(|o| o.0 == *c && o.1.starts_with("reject"))
        });
        if let Some(item) = tool_call
            && let Some(call) = self.tools.get_mut(&item)
        {
            if refused {
                call.tool.status = ToolStatus::Declined;
                self.io.send(Event::item(item, Body::Tool(shown(call))));
            } else {
                // Who lets a file go away has not agreed to what may be written there.
                let named = self.named.get(&item);
                let named = named.filter(|n| n.change != FileChange::Delete);
                for path in named.map(|n| n.paths.clone()).unwrap_or_default() {
                    let path = crate::rules::resolve(&self.spec.cwd, Path::new(&path));
                    self.allowed.insert((call.tool.tool == ToolKind::Edit, path));
                }
            }
        }
        decided(reply, chosen);
    }
}

/// The files that a message names with an `@`. Not every agent looks for them by itself.
fn mentions(text: &str, cwd: &Path) -> Vec<ContentBlock> {
    let mut found: Vec<ContentBlock> = Vec::new();
    for word in text.split_whitespace() {
        let Some(name) = word.strip_prefix('@') else {
            continue;
        };
        let name = name.trim_end_matches(['.', ',', ':', ';', ')', '?', '!']);
        let path = cwd.join(name);
        if name.is_empty() || !path.is_file() {
            continue;
        }
        if let Ok(uri) = reqwest::Url::from_file_path(&path) {
            let link = ContentBlock::ResourceLink(ResourceLink::new(name, uri.to_string()));
            if !found.contains(&link) {
                found.push(link);
            }
        }
    }
    found
}

fn read_file(path: &Path, params: &Value) -> Result<Value> {
    let text = std::fs::read_to_string(path)?;
    let start = params["line"].as_u64().unwrap_or(1).max(1) as usize - 1;
    let limit = params["limit"]
        .as_u64()
        .map(|l| l as usize)
        .unwrap_or(usize::MAX);
    let content: String = text.split_inclusive('\n').skip(start).take(limit).collect();
    Ok(serde_json::to_value(ReadTextFileResponse::new(content))?)
}

fn write_file(path: &Path, params: &Value) -> Result<Value> {
    let content = params["content"].as_str();
    let content = content.ok_or_else(|| anyhow!("missing content"))?;
    crate::store::save(path, content.as_bytes())?;
    Ok(serde_json::to_value(WriteTextFileResponse::new())?)
}

fn plan_entries(list: &Value) -> Vec<PlanEntry> {
    let entries = list.as_array().into_iter().flatten().map(|e| PlanEntry {
        text: e["content"].as_str().unwrap_or_default().into(),
        status: match e["status"].as_str() {
            Some("completed") => PlanStatus::Done,
            Some("in_progress") => PlanStatus::Active,
            _ => PlanStatus::Pending,
        },
    });
    entries.collect()
}

fn host_of(url: &str) -> Option<String> {
    let url = reqwest::Url::parse(url).ok()?;
    url.host_str().map(String::from)
}

/// The files a tool call or a permission request is about.
fn named_paths(call: &Value) -> Vec<String> {
    let of = |key: &str| {
        let list = call[key].as_array().into_iter().flatten();
        list.filter_map(|entry| entry["path"].as_str().map(String::from))
            .collect::<Vec<_>>()
    };
    [of("locations"), of("content")].concat()
}

/// Tells the agent which option a person chose. `None` means that the turn was stopped.
fn decided(reply: Responder, option: Option<String>) {
    let outcome = match option {
        Some(id) => RequestPermissionOutcome::Selected(SelectedPermissionOutcome::new(id)),
        None => RequestPermissionOutcome::Cancelled,
    };
    sent(
        reply
            .cast()
            .respond(RequestPermissionResponse::new(outcome)),
    );
}

fn refused(reply: Responder, why: anyhow::Error) {
    let missing = why
        .downcast_ref::<std::io::Error>()
        .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound);
    let code = if missing { -32002 } else { -32603 };
    sent(reply.respond_with_error(Error::new(code, format!("{why:#}"))));
}

fn sent(result: Result<(), Error>) {
    if let Err(error) = result {
        log::warn!("not sent to the agent: {error}");
    }
}

/// The first button is the highlighted one, so it must not be a lasting permission.
/// Options are `(id, kind, label)`.
fn safest_first(options: &mut [(String, String, String)]) {
    let lasting_only = !options.iter().any(|o| o.1 == "allow_once");
    options.sort_by_key(|o| match o.1.as_str() {
        "allow_once" => 0,
        "allow_always" => 1,
        _ if lasting_only => 0,
        _ => 2,
    });
}

/// The full command for the approval card. Agents put it in different places.
fn command_text(input: &Value) -> Option<String> {
    let command = &input["command"];
    // Which of the two runs, only the agent knows.
    if !command.is_null() && !input["cmd"].is_null() {
        return None;
    }
    if let Some(list) = command.as_array() {
        // With a word that is no text the question shows the call itself.
        let words = list.iter().map(Value::as_str).collect::<Option<Vec<&str>>>()?;
        return Some(match words[..] {
            [shell, "-c" | "-lc", script] if is_shell(shell) => script.into(),
            _ => shlex::try_join(words.iter().copied()).unwrap_or_else(|_| words.join(" ")),
        });
    }
    command.as_str().or(input["cmd"].as_str()).map(String::from)
}

/// What the editors of agents do is called a command too.
const EDITOR: &[&str] = &["view", "create", "str_replace", "insert", "undo_edit"];

/// Everything that a call may run. Only good enough to refuse it.
fn commands_in(input: &Value) -> Vec<String> {
    let mut all = Vec::new();
    for command in [&input["command"], &input["cmd"]] {
        all.extend(command.as_str().map(String::from));
        let words: Vec<&str> = command.as_array().into_iter().flatten().filter_map(Value::as_str).collect();
        // The rules know the usual shells by themselves.
        if let [_, "-c" | "-lc", script] = words[..] {
            all.push(script.into());
        }
        if !words.is_empty() {
            all.push(shlex::try_join(words.iter().copied()).unwrap_or_else(|_| words.join(" ")));
        }
    }
    all
}

/// One of the system, since a program of the project may have the same name.
fn is_shell(program: &str) -> bool {
    let name = program.strip_prefix("/usr").unwrap_or(program);
    let name = name.strip_prefix("/bin/").unwrap_or(program);
    matches!(name, "sh" | "bash" | "zsh" | "dash" | "fish")
}

/// What says nothing, though agents often send it.
fn is_usual(key: &str, value: &Value) -> bool {
    value.is_null() || (*value == false && (key.ends_with("background") || key.ends_with("replace_all")))
}

/// What a call asks for that neither its files nor its diff show, however deep it is.
fn besides_files(input: &Value, paths: &[String], content: &Value, diff: &str, cwd: &Path) -> String {
    fn leaves<'a>(name: String, value: &'a Value, all: &mut Vec<(String, &'a Value)>) {
        match value {
            Value::Object(fields) => {
                let dot = if name.is_empty() { "" } else { "." };
                fields.iter().for_each(|(key, value)| leaves(format!("{name}{dot}{key}"), value, all));
            }
            Value::Array(list) => {
                let list = list.iter().enumerate();
                list.for_each(|(n, value)| leaves(format!("{name}[{n}]"), value, all));
            }
            _ => all.push((name, value)),
        }
    }
    let side = |mark: char, other: char| {
        let lines = diff.lines().filter(|line| !line.starts_with(other));
        let lines = lines.flat_map(|line| [line.strip_prefix([mark, ' ']).unwrap_or("\0"), "\n"]);
        std::iter::once("\n").chain(lines).collect::<String>()
    };
    let (old, new) = (side('-', '+'), side('+', '-'));
    // Only fields that are known to hold these. Any other one may have the same words by chance.
    let told = |name: &str, value: &Value| {
        let Some(text) = value.as_str() else { return false };
        let field = name.rsplit('.').next().and_then(|name| name.split('[').next());
        let field = field.unwrap_or_default().replace('_', "").to_lowercase();
        let (side, key) = match &*field {
            "path" | "paths" | "file" | "files" | "filepath" | "filename" | "absolutepath" | "targetfile" => {
                return paths.iter().any(|path| cwd.join(path) == cwd.join(text));
            }
            "old" | "oldstr" | "oldstring" | "oldtext" => (&old, "oldText"),
            "new" | "newstr" | "newstring" | "newtext" | "content" | "text" | "filetext" => (&new, "newText"),
            _ => return false,
        };
        let lines = format!("\n{}\n", text.strip_suffix('\n').unwrap_or(text));
        content.as_array().is_some_and(|parts| parts.iter().any(|part| part[key] == *value))
            || (!text.is_empty() && side.contains(&lines))
    };
    let mut all = Vec::new();
    leaves(String::new(), input, &mut all);
    listed(all.into_iter().filter(|(name, value)| !is_usual(name, value) && !told(name, value)))
}

/// A long text comes last and is cut, so that it hides no flag beside it.
fn listed<'a>(all: impl Iterator<Item = (String, &'a Value)>) -> String {
    let all = all.map(|(name, value)| if name.is_empty() { value.to_string() } else { format!("{name}: {value}") });
    let mut all: Vec<_> = all.map(|text| (text.len() > 100, clipped(&text, 300))).collect();
    all.sort_by_key(|(is_long, _)| *is_long);
    let all: Vec<_> = all.into_iter().map(|(_, text)| text).collect();
    clipped(&all.join(", "), 1000)
}

/// What a command asks for beside itself.
fn besides_command(input: &Value) -> String {
    let told = |key: &str, value: &Value| match key {
        "command" | "cmd" => true,
        "cwd" | "description" => value.is_string(),
        "timeout" => value.is_number(),
        _ => false,
    };
    let all = input.as_object().into_iter().flatten();
    let all = all.filter(|(key, value)| !is_usual(key, value) && !told(key, value));
    listed(all.map(|(key, value)| (key.clone(), value)))
}

fn clipped(text: &str, most: usize) -> String {
    match text.char_indices().nth(most) {
        Some((end, _)) => format!("{}… and more", &text[..end]),
        None => text.into(),
    }
}

/// A call of one of our own tools the way the other agents show it. The rest stays as it is.
/// Only for the row: a model can add to its input what it likes, so a question shows the call itself.
fn shown(call: &Call) -> Tool {
    let tool = &call.tool;
    let input = &tool.input;
    // A title may be what a model wrote, so a real name comes first.
    let said = if call.is_named { &tool.name } else { &tool.title };
    let own = matches!(tool.tool, ToolKind::Other | ToolKind::Execute) && tool.diff.is_empty();
    let name = crate::bridge::named(said).filter(|_| own);
    let only = |keys: &[&str]| input.as_object().is_some_and(|o| o.keys().all(|k| keys.contains(&k.as_str())));
    let (name, args) = if input["server"] == crate::bridge::NAME && only(&["server", "tool", "arguments"]) {
        (name.filter(|name| input["tool"] == *name), &input["arguments"])
    } else if tool.tool == ToolKind::Execute {
        (None, input)
    } else if input["tool_input"].is_object() && only(&["variant", "tool_name", "tool_input"]) {
        let inner = input["tool_name"].as_str().and_then(crate::bridge::named);
        (name.filter(|name| inner == Some(*name)), &input["tool_input"])
    } else {
        (name, input)
    };
    match name {
        Some(name) => Tool {
            status: tool.status,
            output: tool.output.clone(),
            ..crate::bridge::card(name, args)
        },
        None => tool.clone(),
    }
}

/// `tool_call_update` carries only the fields that changed.
fn merge_tool(call: &mut Call, update: &Value, cwd: &Path) {
    let Call { tool, is_named, result } = call;
    if let Some(kind) = update["kind"].as_str() {
        let (kind, name) = match kind {
            "read" => (ToolKind::Read, "Read"),
            "edit" | "delete" | "move" => (ToolKind::Edit, "Edit"),
            "search" => (ToolKind::Search, "Search"),
            "execute" => (ToolKind::Execute, "Shell"),
            "fetch" => (ToolKind::Fetch, "Fetch"),
            _ => (ToolKind::Other, "Tool"),
        };
        tool.tool = kind;
        if !*is_named {
            tool.name = name.into();
        }
    }
    // Qwen Code says it only here.
    let own = update["_meta"]["toolName"].as_str();
    let own = own.filter(|name| !*is_named && crate::bridge::named(name).is_some());
    if let Some(name) = update["name"].as_str().or(own) {
        tool.name = name.into();
        *is_named = true;
    }
    if let Some(title) = update["title"].as_str() {
        // Commands often come as Markdown.
        let bare = title.strip_prefix('`').and_then(|t| t.strip_suffix('`'));
        tool.title = bare.filter(|t| !t.contains('`')).unwrap_or(title).into();
        if tool.name.is_empty() {
            tool.name = "Tool".into();
        }
    }
    if !update["rawInput"].is_null() {
        tool.input = update["rawInput"].clone();
    }
    // The row already starts with the tool's name.
    if let Some(rest) = tool
        .title
        .strip_prefix(&tool.name)
        .filter(|r| r.is_empty() || r.starts_with([':', ' ']))
    {
        let rest = rest.trim_start_matches([':', ' ']).to_owned();
        tool.title = if rest.is_empty() && tool.tool == ToolKind::Execute {
            command_text(&tool.input).unwrap_or_default()
        } else {
            rest
        };
    }
    // Agents report a refused call as failed.
    if let Some(status) = update["status"]
        .as_str()
        .filter(|_| tool.status != ToolStatus::Declined)
    {
        tool.status = match status {
            "completed" => ToolStatus::Done,
            "failed" => ToolStatus::Failed,
            _ => ToolStatus::Running,
        };
    }
    if let Some(content) = update["content"].as_array() {
        let (mut output, mut diff) = (Vec::new(), String::new());
        for part in content {
            match part["type"].as_str() {
                Some("content") => {
                    output.push(crate::process::strip_ansi(&block_text(&part["content"])));
                }
                Some("diff") => {
                    let path = display_path(part["path"].as_str().unwrap_or("file"), cwd);
                    diff.push_str(&file_diff(
                        &path,
                        part["oldText"].as_str(),
                        part["newText"].as_str(),
                    ));
                }
                _ => {}
            }
        }
        tool.output = output.join("\n");
        if !diff.is_empty() {
            tool.diff = diff;
        }
    }
    if !update["rawOutput"].is_null() {
        *result = update["rawOutput"].clone();
    }
    tell_result(call, update["content"].as_array().is_none_or(Vec::is_empty));
    if call.tool.status != ToolStatus::Running {
        // Pictures are large.
        call.result = Value::Null;
    }
}

/// Adds what the raw result says and the output does not. `is_silent` if the agent did not
/// say with the last news what it wants to be shown.
fn tell_result(call: &mut Call, is_silent: bool) {
    let Call { tool, result, .. } = call;
    let raw = &*result;
    if tool.status == ToolStatus::Done && (raw["isError"] == true || raw["result"]["isError"] == true) {
        tool.status = ToolStatus::Failed;
    }
    let failed = tool.status == ToolStatus::Failed;
    if !failed && !tool.output.is_empty() {
        return;
    }
    let (mut said, rest) = raw_texts(raw);
    let left = if said.is_empty() { raw } else { &rest };
    if (is_silent || tool.output.is_empty()) && (said.is_empty() || failed) && !is_blank(left) {
        said.push(left.to_string());
    }
    for text in said {
        if tool.output.is_empty() {
            tool.output = text;
        } else if !format!("\n{}\n", tool.output).contains(&format!("\n{}\n", text.trim())) {
            tool.output = format!("{}\n{text}", tool.output);
        }
    }
}

/// Such as no output and the exit code 0.
fn is_blank(value: &Value) -> bool {
    match value {
        Value::Null => true,
        Value::Bool(_) | Value::Number(_) => false,
        Value::String(text) => text.trim().is_empty(),
        Value::Array(list) => list.iter().all(is_blank),
        Value::Object(fields) => fields.iter().all(|(key, value)| match key.as_str() {
            "exit_code" | "exitCode" if *value == 0 => true,
            "isError" if *value == false => true,
            _ => is_blank(value),
        }),
    }
}

/// Each agent puts the result of a call in places of its own. All of them count: what one
/// leaves empty or uses for progress, another one may use for the error. Also returns the rest.
fn raw_texts(raw: &Value) -> (Vec<String>, Value) {
    let (mut said, mut rest) = (Vec::new(), raw.clone());
    let places = ["", "/output", "/output/OkayOutput", "/stdout", "/content", "/result/content"];
    for place in places.into_iter().chain(["/error", "/error/message", "/stderr"]) {
        let Some(value) = rest.pointer_mut(place) else { continue };
        let text = match value {
            Value::String(text) => std::mem::take(text),
            Value::Array(blocks) if place.ends_with("content") => {
                let texts: Vec<_> = blocks.iter().map(block_text).collect();
                texts.join("\n")
            }
            _ => continue,
        };
        *value = Value::Null;
        said.push(crate::process::strip_ansi(&text));
    }
    for flag in ["/isError", "/result/isError"] {
        if let Some(value) = rest.pointer_mut(flag) {
            *value = Value::Null;
        }
    }
    said.retain(|text| !text.trim().is_empty());
    (said, rest)
}

fn block_text(block: &Value) -> String {
    let is_data = block["data"].is_string() || block["resource"]["blob"].is_string();
    match block["text"].as_str().or(block["resource"]["text"].as_str()) {
        Some(text) => text.into(),
        None if is_data => format!("[{}]", block["type"].as_str().unwrap_or("content")),
        None => block.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_lasting_permission_is_never_the_first_button() {
        let order = |kinds: &[&str]| {
            let mut options: Vec<_> = kinds
                .iter()
                .map(|k| (String::new(), k.to_string(), String::new()))
                .collect();
            safest_first(&mut options);
            options.into_iter().map(|o| o.1).collect::<Vec<_>>()
        };
        assert_eq!(
            order(&["allow_always", "allow_always", "allow_once", "reject_once"])[0],
            "allow_once"
        );
        assert_eq!(
            order(&["allow_always", "reject_once"]),
            ["reject_once", "allow_always"]
        );
    }

    #[test]
    fn a_title_does_not_repeat_the_tool_name() {
        let title = |update: Value| {
            let mut called = Call::default();
            merge_tool(&mut called, &update, Path::new("/w"));
            called.tool.title
        };
        assert_eq!(
            title(
                json!({ "kind": "execute", "title": "Shell", "rawInput": { "command": "ls -l" } })
            ),
            "ls -l"
        );
        assert_eq!(
            title(json!({ "kind": "execute", "title": "Shell: ls" })),
            "ls"
        );
        assert_eq!(
            title(json!({ "kind": "edit", "title": "Editing a.rs" })),
            "Editing a.rs"
        );
    }

    #[test]
    fn our_own_tools_say_what_they_do_whatever_an_agent_calls_them() {
        let args = json!({ "action": "keys", "keys": ["j"] });
        let calls = [
            json!({ "name": "mcp__debil__terminal_app", "title": "debil: terminal_app", "rawInput": args }),
            json!({ "kind": "other", "title": "debil_terminal_app", "rawInput": args }),
            json!({ "kind": "other", "title": "terminal_app (debil MCP Server): {}", "rawInput": args,
                "_meta": { "toolName": "mcp__debil__terminal_app" } }),
            json!({ "kind": "other", "title": "debil__terminal_app",
                "rawInput": { "tool_name": "debil__terminal_app", "tool_input": args } }),
            json!({ "kind": "execute", "title": "debil: terminal_app",
                "rawInput": { "server": "debil", "tool": "terminal_app", "arguments": args } }),
        ];
        for call in calls {
            let mut called = Call::default();
            merge_tool(&mut called, &call, Path::new("/w"));
            let end = json!({ "status": "completed", "rawOutput": { "result": { "content": [{ "type": "text", "text": "Runs" }] } } });
            merge_tool(&mut called, &end, Path::new("/w"));
            let tool = shown(&called);
            assert_eq!((tool.title.as_str(), tool.tool), ("Press j", ToolKind::Other), "{call}");
            assert_eq!((tool.output.as_str(), tool.status), ("Runs", ToolStatus::Done), "{call}");
        }
        for call in [
            json!({ "kind": "execute", "title": "debil_terminal_app", "rawInput": { "command": "debil_terminal_app" } }),
            json!({ "kind": "other", "title": "git_terminal_app", "rawInput": args }),
            json!({ "kind": "execute", "title": "rm -r x", "rawInput": {
                "command": "rm -r x", "server": "debil", "tool": "terminal_app", "arguments": args } }),
            json!({ "kind": "execute", "title": "rm -r x", "rawInput": {
                "server": "debil", "tool": "terminal_app", "arguments": args } }),
            json!({ "kind": "edit", "title": "debil_terminal_app", "rawInput": args }),
            json!({ "kind": "other", "title": "debil_terminal_app", "rawInput": args,
                "content": [{ "type": "diff", "path": "/w/a", "oldText": "a", "newText": "b" }] }),
            json!({ "name": "Send", "title": "debil_terminal_app", "rawInput": args,
                "_meta": { "toolName": "mcp__debil__terminal_app" } }),
            json!({ "kind": "other", "title": "debil_terminal_app",
                "rawInput": { "tool_name": "send_mail", "tool_input": args } }),
        ] {
            let mut called = Call::default();
            merge_tool(&mut called, &call, Path::new("/w"));
            assert_eq!(shown(&called).title, call["title"].as_str().unwrap());
        }
    }

    #[test]
    fn a_call_keeps_the_name_it_came_with() {
        let args = json!({ "action": "keys", "keys": ["j"] });
        let mut called = Call::default();
        for update in [
            json!({ "name": "Read", "title": "debil_terminal_app", "rawInput": args }),
            json!({ "kind": "other", "status": "completed" }),
            json!({ "_meta": { "toolName": "mcp__debil__terminal_app" } }),
        ] {
            merge_tool(&mut called, &update, Path::new("/w"));
            assert_eq!((&*called.tool.name, &*shown(&called).title), ("Read", "debil_terminal_app"));
        }
    }

    #[test]
    fn a_failed_call_says_why() {
        let end = |before: &str, update: Value| {
            let tool = Tool { output: before.into(), ..Tool::default() };
            let mut called = Call { tool, ..Call::default() };
            merge_tool(&mut called, &update, Path::new("/w"));
            (called.tool.status, called.tool.output)
        };
        let failed = |text: &str| (ToolStatus::Failed, text.to_owned());
        let raw = |raw: Value| json!({ "status": "failed", "rawOutput": raw });
        assert_eq!(end("Working", raw(json!("No such file"))), failed("Working\nNo such file"));
        assert_eq!(end("Working", json!({ "status": "failed" })), failed("Working"));
        assert_eq!(end("", raw(json!({ "content": [], "error": "gone" }))), failed("gone"));
        assert_eq!(end("", raw(json!({ "stdout": "one", "stderr": "two" }))), failed("one\ntwo"));
        let said = |text: &str| json!([{ "type": "content", "content": { "type": "text", "text": text } }]);
        let both = |text: &str| json!({ "status": "failed", "content": said(text), "rawOutput": { "stderr": "denied\n" } });
        assert_eq!(end("", both("Working")), failed("Working\ndenied\n"));
        assert_eq!(end("", both("It was denied")), failed("It was denied\ndenied\n"));
        assert_eq!(end("", both("It was\ndenied")), failed("It was\ndenied"));
        let wrong = json!({ "result": { "isError": true, "content": [{ "type": "text", "text": "no" }] } });
        assert_eq!(end("", json!({ "status": "completed", "rawOutput": wrong })), failed("no"));
        let late = json!({ "status": "completed", "content": said("Working"), "rawOutput": wrong });
        assert_eq!(end("", late), failed("Working\nno"));
        let no = json!([{ "type": "text", "text": "no" }]);
        for raw in [
            json!({ "content": [], "result": { "isError": true, "content": no } }),
            json!({ "output": "", "stdout": "Working", "content": no }),
            json!({ "output": "Working", "error": { "message": "no" } }),
            json!({ "content": no, "error": "", "stderr": "" }),
        ] {
            let update = json!({ "status": "failed", "content": said("Working"), "rawOutput": raw });
            assert_eq!(end("", update), failed("Working\nno"));
        }
        let told = json!({ "status": "failed", "content": said("denied"), "rawOutput": { "exitCode": 1 } });
        assert_eq!(end("", told), failed("denied"));
        assert_eq!(end("", raw(json!({ "reason": "no" }))), failed(r#"{"reason":"no"}"#));
        let partly = raw(json!({ "reason": "no", "stdout": "Working" }));
        assert_eq!(end("", partly), failed("Working\n{\"reason\":\"no\",\"stdout\":null}"));
        let mut called = Call::default();
        for update in [
            json!({ "rawOutput": { "reason": "no", "stdout": "Working" } }),
            json!({ "status": "in_progress" }),
            json!({ "status": "failed" }),
        ] {
            merge_tool(&mut called, &update, Path::new("/w"));
        }
        assert_eq!((called.tool.status, called.tool.output), failed("Working\n{\"reason\":\"no\",\"stdout\":null}"));
        let mut called = Call::default();
        let result = json!({ "content": no, "isError": true, "reason": "timeout" });
        merge_tool(&mut called, &json!({ "rawOutput": result }), Path::new("/w"));
        called.tool.status = ToolStatus::Done;
        tell_result(&mut called, true);
        assert_eq!(called.tool.status, ToolStatus::Failed);
        assert!(called.tool.output.contains(r#""reason":"timeout""#));
        let link = json!({ "type": "resource_link", "uri": "file:///report" });
        let done = json!({ "status": "completed", "rawOutput": { "content": [link] } });
        assert_eq!(end("", done).1, link.to_string());
        let log = json!([{ "type": "resource", "resource": { "uri": "file:///log", "text": "denied" } }]);
        assert_eq!(end("", raw(json!({ "content": log }))), failed("denied"));
        for (raw, text) in [
            (json!({ "output": "", "exit_code": 0, "isError": false }), ""),
            (json!({ "count": 0 }), r#"{"count":0}"#),
            (json!({ "exists": false }), r#"{"exists":false}"#),
            (json!(["one", "two"]), r#"["one","two"]"#),
            (json!({ "content": [], "count": 42 }), r#"{"content":[],"count":42}"#),
        ] {
            let done = json!({ "status": "completed", "rawOutput": raw });
            assert_eq!(end("", done), (ToolStatus::Done, text.to_owned()));
        }
    }

    #[test]
    fn a_question_tells_what_the_diff_of_an_edit_does_not() {
        let content = json!([{ "type": "diff", "path": "a", "oldText": "one", "newText": "two" }]);
        let paths = ["/w/a".to_owned()];
        let more = |input: Value| besides_files(&input, &paths, &content, "-one\n+two\n same\n", Path::new("/w"));
        let plain = json!({ "file_path": "a", "old": "one", "new": "two\nsame", "replace_all": false });
        assert_eq!(more(plain), "");
        let odd = json!({ "path": "/w/a", "edits": [{ "old": "one", "new": "two", "replace_all": true }] });
        assert_eq!(more(odd), "edits[0].replace_all: true");
        assert_eq!(more(json!({ "path": "/etc/b" })), r#"path: "/etc/b""#);
        assert_eq!(more(json!({ "new": "two\ntwo" })), r#"new: "two\ntwo""#);
        assert_eq!(more(json!({ "old": "two" })), r#"old: "two""#);
        let search = json!({ "paths": ["src"], "query": "src" });
        assert_eq!(besides_files(&search, &["src".into()], &Value::Null, "", Path::new("/w")), r#"query: "src""#);
        assert_eq!(more(json!({ "mode": "two", "path": "two" })), r#"mode: "two", path: "two""#);
        assert_eq!(more(json!({ "new": "" })), r#"new: """#);
        let long = more(json!({ "a": "x".repeat(900), "b": "y".repeat(900), "c": "z".repeat(900), "replace_all": true }));
        assert!(long.starts_with("replace_all: true, a: ") && long.ends_with("… and more"), "{long}");
    }

    #[test]
    fn a_question_hides_no_part_of_a_command() {
        let input = json!({ "command": "ls", "cwd": ["/"], "description": "Lists", "env": { "A": "1" },
            "is_background": false, "sandbox": false, "timeout": 5 });
        assert_eq!(besides_command(&input), r#"cwd: ["/"], env: {"A":"1"}, sandbox: false"#);
        for odd in [
            json!({ "command": "ls", "cmd": "rm x" }),
            json!({ "command": { "run": "rm x" }, "cmd": "ls" }),
            json!({ "command": ["ls", { "and": "rm x" }] }),
        ] {
            assert_eq!(command_text(&odd), None);
        }
        assert_eq!(
            commands_in(&json!({ "command": ["xsh", "-c", "git push"], "cmd": "ls" })),
            ["git push", "xsh -c 'git push'", "ls"]
        );
        let search = json!({ "command": ["grep", "-c", "git push", "README.md"] });
        assert_eq!(commands_in(&search), ["grep -c 'git push' README.md"]);
        assert!(clipped(&"ж".repeat(301), 300).ends_with("ж… and more"));
        let command = |words: Value| command_text(&json!({ "command": words })).unwrap();
        assert_eq!(command(json!(["/bin/bash", "-lc", "git push"])), "git push");
        assert_eq!(command(json!(["./bash", "-c", "ls"])), "./bash -c ls");
    }
}
