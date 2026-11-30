use std::path::{Path, PathBuf};

use kova_protocol::rpc::RpcError;

/// Prepares Kova's zero-intrusion temporary `ZDOTDIR` bootstrap scripts under
/// `$KOVA_HOME/runtime/zsh-init/`.
///
/// Guarantees:
/// 1. Never edits or touches the user's `~/.zshrc`, `~/.zshenv`, `~/.zprofile`, or `~/.zlogin`.
/// 2. Produces zero stdout/stderr bytes during startup (100% compatible with p10k Instant Prompt).
/// 3. Restores `ZDOTDIR` to its original state BEFORE sourcing user's `.zshrc`.
/// 4. Never overwrites `PROMPT`, `PS1`, or `RPROMPT`; appends non-destructive `add-zsh-hook`
///    `precmd`/`preexec` hooks emitting OSC 133 & OSC 7.
pub fn ensure_zsh_init_dir(kova_home: &Path) -> Result<PathBuf, RpcError> {
    let dir = kova_home.join("runtime").join("zsh-init");
    std::fs::create_dir_all(&dir)
        .map_err(|e| RpcError::internal(format!("failed creating zsh-init dir: {e}")))?;

    write_script(&dir.join(".zshenv"), ZSHENV_SCRIPT)?;
    write_script(&dir.join(".zprofile"), ZPROFILE_SCRIPT)?;
    write_script(&dir.join(".zshrc"), ZSHRC_SCRIPT)?;
    write_script(&dir.join(".zlogin"), ZLOGIN_SCRIPT)?;

    Ok(dir)
}

fn write_script(path: &Path, content: &str) -> Result<(), RpcError> {
    // Only rewrite if missing or changed; set read-only owner permissions.
    let needs_write = match std::fs::read_to_string(path) {
        Ok(existing) => existing != content,
        Err(_) => true,
    };
    if needs_write {
        #[cfg(unix)]
        if path.exists() {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
        }
        std::fs::write(path, content)
            .map_err(|e| RpcError::internal(format!("failed writing {}: {e}", path.display())))?;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o444))
            .map_err(|e| RpcError::internal(format!("failed chmod {}: {e}", path.display())))?;
    }
    Ok(())
}

const ZSHENV_SCRIPT: &str = r#"# Kova v2 non-intrusive ZDOTDIR bootstrap (.zshenv) - zero startup output
__kova_user_zdotdir="${KOVA_USER_ZDOTDIR:-$HOME}"
if [[ -r "${__kova_user_zdotdir}/.zshenv" ]]; then
  builtin source "${__kova_user_zdotdir}/.zshenv"
fi
"#;

const ZPROFILE_SCRIPT: &str = r#"# Kova v2 non-intrusive ZDOTDIR bootstrap (.zprofile) - zero startup output
__kova_user_zdotdir="${KOVA_USER_ZDOTDIR:-$HOME}"
if [[ -r "${__kova_user_zdotdir}/.zprofile" ]]; then
  builtin source "${__kova_user_zdotdir}/.zprofile"
fi
"#;

const ZSHRC_SCRIPT: &str = r#"# Kova v2 non-intrusive ZDOTDIR bootstrap (.zshrc) - zero startup output
__kova_user_zdotdir="${KOVA_USER_ZDOTDIR:-$HOME}"

# Restore user ZDOTDIR BEFORE sourcing user config so OMZ/p10k see untouched environment.
if [[ "${KOVA_USER_ZDOTDIR_WAS_SET:-0}" == "1" ]]; then
  export ZDOTDIR="${KOVA_USER_ZDOTDIR}"
else
  unset ZDOTDIR
fi

# Enable native Powerlevel10k shell integration without modifying PROMPT/PS1/RPROMPT.
export POWERLEVEL9K_TERM_SHELL_INTEGRATION=true

if [[ -r "${__kova_user_zdotdir}/.zshrc" ]]; then
  builtin source "${__kova_user_zdotdir}/.zshrc"
fi

# Attach non-destructive OSC 133 / OSC 7 hooks after user theme has initialized.
if [[ -z "${__KOVA_HOOKS_INSTALLED:-}" ]]; then
  typeset -g __KOVA_HOOKS_INSTALLED=1
  typeset -g __KOVA_CMD_RUNNING=0
  builtin autoload -Uz add-zsh-hook 2>/dev/null || true

  __kova_preexec() {
    __KOVA_CMD_RUNNING=1
    local __kova_cmd="${1//$'\n'/ }"
    builtin printf '\e]133;C;cmd=%s\a' "${__kova_cmd}"
  }

  __kova_precmd() {
    local __kova_ec=$?
    if (( __KOVA_CMD_RUNNING == 1 )); then
      builtin printf '\e]133;D;%d\a' "${__kova_ec}"
      __KOVA_CMD_RUNNING=0
    fi
    builtin printf '\e]7;file://%s%s\a' "${HOST:-localhost}" "${PWD}"
    builtin printf '\e]133;A\a'
  }

  add-zsh-hook preexec __kova_preexec 2>/dev/null || true
  add-zsh-hook precmd __kova_precmd 2>/dev/null || true
fi
"#;

const ZLOGIN_SCRIPT: &str = r#"# Kova v2 non-intrusive ZDOTDIR bootstrap (.zlogin) - zero startup output
__kova_user_zdotdir="${KOVA_USER_ZDOTDIR:-$HOME}"
if [[ -r "${__kova_user_zdotdir}/.zlogin" ]]; then
  builtin source "${__kova_user_zdotdir}/.zlogin"
fi
"#;
