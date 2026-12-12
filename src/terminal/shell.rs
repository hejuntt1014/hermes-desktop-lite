use portable_pty::CommandBuilder;
use std::{
    env,
    ffi::{OsStr, OsString},
    path::{Path, PathBuf},
};

fn executable(path: &Path) -> bool {
    let Ok(meta) = path.metadata() else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if meta.permissions().mode() & 0o111 == 0 {
            return false;
        }
    }
    meta.is_file()
}

fn find_shell(name: &str) -> Option<PathBuf> {
    let path = Path::new(name.trim());
    if path.is_absolute() {
        return executable(path).then(|| path.to_owned());
    }
    // Only look up bare names on PATH, never relative to a tab's workspace.
    if path.file_name()? != path.as_os_str() {
        return None;
    }
    env::split_paths(&env::var_os("PATH")?)
        .filter(|dir| dir.is_absolute())
        .find_map(|dir| {
            let mut candidate = dir.join(path);
            if cfg!(windows) && candidate.extension().is_none() {
                candidate.set_extension("exe");
            }
            executable(&candidate).then_some(candidate)
        })
}

fn resolve_shell(
    windows: bool,
    var: impl Fn(&str) -> Option<String>,
    find: impl Fn(&str) -> Option<PathBuf>,
) -> PathBuf {
    if let Some(shell) = var("HERMES_DESKTOP_SHELL").and_then(|s| find(s.trim())) {
        return shell;
    }
    if !windows {
        return var("SHELL")
            .and_then(|s| find(s.trim()))
            .or_else(|| {
                ["/bin/zsh", "/bin/bash", "/bin/sh"]
                    .into_iter()
                    .find_map(find)
            })
            .unwrap_or_else(|| "/bin/sh".into());
    }

    let root = var("SystemRoot")
        .or_else(|| var("windir"))
        .unwrap_or_else(|| r"C:\Windows".into());
    find("pwsh.exe")
        .or_else(|| {
            find(&format!(
                r"{root}\System32\WindowsPowerShell\v1.0\powershell.exe"
            ))
        })
        .or_else(|| find("powershell.exe"))
        .or_else(|| var("COMSPEC").and_then(|s| find(&s)))
        .unwrap_or_else(|| "cmd.exe".into())
}

fn shell_args(shell: &Path) -> &'static [&'static str] {
    let name = shell
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase();
    if name.starts_with("pwsh") || name.starts_with("powershell") {
        &["-NoLogo"]
    } else if name == "cmd" {
        &[]
    } else if name.contains("bash") || name.contains("zsh") {
        &["-il"]
    } else {
        &["-i"]
    }
}

fn keep_env(key: &OsStr) -> bool {
    let key = key.to_string_lossy();
    !matches!(key.as_ref(), "NO_COLOR" | "FORCE_COLOR" | "COLORFGBG")
        && !["npm_config_", "npm_package_", "pnpm_config_"]
            .iter()
            .any(|prefix| key.starts_with(prefix))
}

fn lc_ctype<'a>(mac: bool, current: Option<&'a OsStr>, lang: Option<&'a OsStr>) -> &'a OsStr {
    current.filter(|s| !s.is_empty()).unwrap_or_else(|| {
        if mac {
            OsStr::new("UTF-8")
        } else {
            lang.filter(|s| !s.is_empty())
                .unwrap_or(OsStr::new("C.UTF-8"))
        }
    })
}

fn terminal_env(cmd: &mut CommandBuilder, vars: impl Iterator<Item = (OsString, OsString)>) {
    cmd.env_clear();
    for (key, value) in vars {
        if keep_env(&key) {
            cmd.env(key, value);
        }
    }
    let locale = lc_ctype(
        cfg!(target_os = "macos"),
        cmd.get_env("LC_CTYPE"),
        cmd.get_env("LANG"),
    )
    .to_owned();
    cmd.env("LC_CTYPE", locale);
    cmd.env("TERM", "xterm-256color");
    cmd.env("COLORTERM", "truecolor");
    cmd.env("TERM_PROGRAM", "Hermes");
    cmd.env("TERM_PROGRAM_VERSION", env!("CARGO_PKG_VERSION"));
    cmd.env("HERMES_DESKTOP_TERMINAL", "1");
    #[cfg(windows)]
    for (key, value) in [("MSYS_NO_PATHCONV", "1"), ("MSYS2_ARG_CONV_EXCL", "*")] {
        if cmd.get_env(key).is_none() {
            cmd.env(key, value);
        }
    }
}

fn safe_cwd(cwd: &str, home: Option<PathBuf>, is_dir: impl Fn(&Path) -> bool) -> Option<PathBuf> {
    if !cwd.is_empty() && is_dir(Path::new(cwd)) {
        Some(cwd.into())
    } else {
        home
    }
}

pub(super) fn ssh_command(target: &crate::ssh::Target, cwd: &str) -> (CommandBuilder, super::Event) {
    let mut cmd = target.terminal(cwd);
    terminal_env(&mut cmd, env::vars_os());
    if let Some(home) = dirs::home_dir() {
        cmd.cwd(home);
    }
    let ready = super::Event::Ready {
        shell: target.url.to_string(),
        cwd: cwd.to_owned(),
        trimmed: false,
    };
    (cmd, ready)
}

pub(super) fn command(cwd: &str) -> (CommandBuilder, super::Event) {
    let shell = resolve_shell(
        cfg!(windows),
        |key| env::var(key).ok().filter(|s| !s.is_empty()),
        find_shell,
    );
    let mut cmd = CommandBuilder::new(&shell);
    cmd.args(shell_args(&shell));
    terminal_env(&mut cmd, env::vars_os());
    let cwd = safe_cwd(cwd, dirs::home_dir(), Path::is_dir);
    if let Some(dir) = &cwd {
        cmd.cwd(dir);
    }
    let ready = super::Event::Ready {
        shell: shell
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned(),
        cwd: cwd.unwrap_or_default().display().to_string(),
        trimmed: false,
    };
    (cmd, ready)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn choose(windows: bool, vars: &[(&str, &str)], installed: &[&str]) -> PathBuf {
        resolve_shell(
            windows,
            |key| {
                vars.iter()
                    .find(|(k, _)| *k == key)
                    .map(|(_, v)| v.to_string())
            },
            |name| installed.contains(&name).then(|| PathBuf::from(name)),
        )
    }

    #[test]
    fn posix_prefers_executable_override_then_user_shell_then_defaults() {
        let vars = [
            ("HERMES_DESKTOP_SHELL", " fish "),
            ("SHELL", "/custom/bash"),
        ];
        assert_eq!(
            choose(false, &vars, &["/custom/bash", "fish"]),
            Path::new("fish")
        );
        assert_eq!(
            choose(false, &vars, &["/custom/bash", "/bin/zsh"]),
            Path::new("/custom/bash")
        );
        assert_eq!(
            choose(false, &vars, &["/bin/bash", "/bin/zsh"]),
            Path::new("/bin/zsh")
        );
        assert_eq!(
            choose(false, &[], &["/bin/sh", "/bin/bash"]),
            Path::new("/bin/bash")
        );
        assert_eq!(choose(false, &[], &["/bin/sh"]), Path::new("/bin/sh"));
    }

    #[test]
    fn windows_ignores_shell_and_prefers_powershell_before_comspec() {
        let vars = [
            ("SHELL", "sh"),
            ("SystemRoot", r"D:\Win"),
            ("COMSPEC", "cmd.exe"),
        ];
        let builtin = r"D:\Win\System32\WindowsPowerShell\v1.0\powershell.exe";
        let installed = ["pwsh.exe", builtin, "cmd.exe", "sh"];
        assert_eq!(choose(true, &vars, &installed), Path::new("pwsh.exe"));
        assert_eq!(choose(true, &vars, &installed[1..]), Path::new(builtin));
        assert_eq!(choose(true, &vars, &installed[2..]), Path::new("cmd.exe"));
        assert_eq!(
            choose(true, &[("HERMES_DESKTOP_SHELL", "sh")], &installed),
            Path::new("sh")
        );
        assert_eq!(choose(true, &[], &[]), Path::new("cmd.exe"));
    }

    #[test]
    fn flags_follow_the_shell_family() {
        for name in ["bash", "zsh", "bash.exe"] {
            assert_eq!(shell_args(Path::new(name)), &["-il"]);
        }
        for name in ["sh", "fish"] {
            assert_eq!(shell_args(Path::new(name)), &["-i"]);
        }
        for name in ["pwsh.exe", "PowerShell.exe"] {
            assert_eq!(shell_args(Path::new(name)), &["-NoLogo"]);
        }
        assert!(shell_args(Path::new("CMD.EXE")).is_empty());
    }

    #[test]
    fn locale_respects_explicit_values_and_platform_defaults() {
        let lang = OsStr::new("zh_CN.UTF-8");
        for mac in [false, true] {
            assert_eq!(lc_ctype(mac, Some(lang), None), lang);
        }
        assert_eq!(lc_ctype(true, None, Some(lang)), "UTF-8");
        assert_eq!(lc_ctype(false, Some(OsStr::new("")), Some(lang)), lang);
        assert_eq!(lc_ctype(false, None, None), "C.UTF-8");
    }

    #[test]
    fn scrub_launch_settings_but_preserve_user_configuration() {
        for name in [
            "npm_config_prefix",
            "npm_package_name",
            "pnpm_config_path",
            "NO_COLOR",
            "COLORFGBG",
            "FORCE_COLOR",
        ] {
            assert!(!keep_env(OsStr::new(name)));
        }
        for name in ["NPM_CONFIG_REGISTRY", "PATH", "HOME", "LANG"] {
            assert!(keep_env(OsStr::new(name)));
        }
    }

    #[test]
    fn terminal_environment_overrides_color_settings_and_keeps_other_values() {
        let mut cmd = CommandBuilder::new("sh");
        let vars = [
            ("TERM", "dumb"),
            ("COLORTERM", "no"),
            ("NO_COLOR", "1"),
            ("EDITOR", "vi"),
        ];
        terminal_env(
            &mut cmd,
            vars.into_iter().map(|(k, v)| (k.into(), v.into())),
        );
        assert_eq!(cmd.get_env("TERM"), Some(OsStr::new("xterm-256color")));
        assert_eq!(cmd.get_env("COLORTERM"), Some(OsStr::new("truecolor")));
        assert_eq!(cmd.get_env("EDITOR"), Some(OsStr::new("vi")));
        assert!(cmd.get_env("NO_COLOR").is_none());
    }

    #[test]
    fn use_workspace_directory_or_fall_back_to_home() {
        let home = Some(PathBuf::from("home"));
        let dir = |p: &Path| p == Path::new("workspace");
        assert_eq!(
            safe_cwd("workspace", home.clone(), dir),
            Some("workspace".into())
        );
        assert_eq!(safe_cwd("", home.clone(), |_| true), home);
        assert_eq!(safe_cwd("file", home.clone(), dir), home);
        assert_eq!(safe_cwd("missing", home.clone(), dir), home);
    }
}
