use kova_protocol::mcp::strip_ansi;
use kova_protocol::session::PtyCommandBlock;
use uuid::Uuid;

use crate::platform::now_ms;
use crate::security::vault::Redactor;

const MAX_COMMAND_OUTPUT_BYTES: usize = 256 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ParserState {
    Normal,
    Esc,
    Osc,
    OscEsc,
}

/// Streaming OSC 133 (command boundaries & exit codes) + OSC 7 (cwd) parser.
pub struct OscParser {
    session_id: String,
    state: ParserState,
    osc_buf: Vec<u8>,
    current_cwd: Option<String>,
    active_command: Option<ActiveCommand>,
    redactor: Redactor,
}

struct ActiveCommand {
    id: String,
    command: String,
    cwd: Option<String>,
    started_at: u64,
    raw_output: Vec<u8>,
    capturing_output: bool,
}

impl OscParser {
    pub fn new(session_id: String, redactor: Redactor) -> Self {
        Self {
            session_id,
            state: ParserState::Normal,
            osc_buf: Vec::new(),
            current_cwd: None,
            active_command: None,
            redactor,
        }
    }

    pub fn current_cwd(&self) -> Option<String> {
        self.current_cwd.clone()
    }

    /// Feeds raw PTY bytes and returns any completed `PtyCommandBlock`s.
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<PtyCommandBlock> {
        let mut completed = Vec::new();

        for &b in bytes {
            match self.state {
                ParserState::Normal => {
                    if b == 0x1B {
                        self.state = ParserState::Esc;
                    } else if let Some(ref mut active) = self.active_command {
                        if active.capturing_output
                            && active.raw_output.len() < MAX_COMMAND_OUTPUT_BYTES
                        {
                            active.raw_output.push(b);
                        }
                    }
                }
                ParserState::Esc => {
                    if b == b']' {
                        self.osc_buf.clear();
                        self.state = ParserState::Osc;
                    } else {
                        if let Some(ref mut active) = self.active_command {
                            if active.capturing_output
                                && active.raw_output.len() + 2 <= MAX_COMMAND_OUTPUT_BYTES
                            {
                                active.raw_output.push(0x1B);
                                active.raw_output.push(b);
                            }
                        }
                        self.state = ParserState::Normal;
                    }
                }
                ParserState::Osc => {
                    if b == 0x07 {
                        let payload = String::from_utf8_lossy(&self.osc_buf).into_owned();
                        self.osc_buf.clear();
                        self.state = ParserState::Normal;
                        if let Some(block) = self.handle_osc(&payload) {
                            completed.push(block);
                        }
                    } else if b == 0x1B {
                        self.state = ParserState::OscEsc;
                    } else if self.osc_buf.len() < 4096 {
                        self.osc_buf.push(b);
                    }
                }
                ParserState::OscEsc => {
                    if b == b'\\' {
                        let payload = String::from_utf8_lossy(&self.osc_buf).into_owned();
                        self.osc_buf.clear();
                        self.state = ParserState::Normal;
                        if let Some(block) = self.handle_osc(&payload) {
                            completed.push(block);
                        }
                    } else {
                        self.osc_buf.push(0x1B);
                        self.osc_buf.push(b);
                        self.state = ParserState::Osc;
                    }
                }
            }
        }

        completed
    }

    fn handle_osc(&mut self, payload: &str) -> Option<PtyCommandBlock> {
        // OSC 7: file://<host>/<path>
        if let Some(uri) = payload.strip_prefix("7;") {
            if let Some(rest) = uri.strip_prefix("file://") {
                if let Some(idx) = rest.find('/') {
                    self.current_cwd = Some(rest[idx..].to_string());
                }
            }
            return None;
        }

        // OSC 133: FinalTerm / VS Code / Powerlevel10k semantic shell integration
        if let Some(rest) = payload.strip_prefix("133;") {
            let mut parts = rest.splitn(2, ';');
            let marker = parts.next().unwrap_or("");
            let extra = parts.next().unwrap_or("");

            match marker {
                "A" => {
                    // Prompt start: close dangling active command if D was missed.
                    return None;
                }
                "C" => {
                    // Command execution start; optional command text carried after `;` or `cmd=`.
                    let cmd_text = extra
                        .strip_prefix("cmd=")
                        .unwrap_or(extra)
                        .trim()
                        .to_string();
                    self.active_command = Some(ActiveCommand {
                        id: format!("cmd-{}", Uuid::new_v4().simple()),
                        command: self.redactor.redact(&cmd_text),
                        cwd: self.current_cwd.clone(),
                        started_at: now_ms(),
                        raw_output: Vec::new(),
                        capturing_output: true,
                    });
                    return None;
                }
                "D" => {
                    // Command finished with optional exit code: `133;D;0` or `133;D;127;...`
                    let exit_code = extra
                        .split(';')
                        .next()
                        .and_then(|s| s.trim().parse::<i32>().ok());
                    if let Some(active) = self.active_command.take() {
                        let raw_str = String::from_utf8_lossy(&active.raw_output);
                        let stripped = strip_ansi(&raw_str).replace('\r', "");
                        let clean_output = self.redactor.redact(stripped.trim());
                        return Some(PtyCommandBlock {
                            id: active.id,
                            session_id: self.session_id.clone(),
                            command: active.command,
                            exit_code,
                            cwd: active.cwd.or_else(|| self.current_cwd.clone()),
                            started_at: active.started_at,
                            finished_at: Some(now_ms()),
                            clean_output,
                        });
                    }
                    return None;
                }
                _ => {}
            }
        }

        None
    }
}
