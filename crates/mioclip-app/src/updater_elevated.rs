//! Elevated Windows self-update helper (`MioClip.exe --apply-elevated-update ...`).
//!
//! When MioClip is installed via Inno Setup in Administrator / All Users mode
//! (e.g. `C:\Program Files\MioClip`), a non-elevated process cannot write into
//! the install directory or its parent. This module stages the verified update
//! archive plus a copy of the running executable into `%TEMP%`, invokes it via
//! `ShellExecuteExW("runas")`, waits for the old process to exit, re-verifies
//! SHA-256 and target identity, swaps files in place using `nsh_updater`,
//! updates Inno Setup's `DisplayVersion` best-effort, and relaunches the app
//! de-elevated under the desktop shell's user token.

#![cfg_attr(not(target_os = "windows"), allow(dead_code))]

use std::{
    ffi::OsString,
    fs,
    io::Read,
    path::{Path, PathBuf},
};

use nsh_updater::install::Installation;
use sha2::{Digest, Sha256};

pub const ELEVATED_UPDATE_FLAG: &str = "--apply-elevated-update";
pub const UAC_STAGE_PREFIX: &str = "mioclip-uac-update-";
const MIOCLIP_APP_ID: &str = "com.unifan.mioclip";

#[cfg(target_os = "windows")]
const INNO_UNINSTALL_SUBKEY: &str =
    r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\com.unifan.mioclip_is1";
#[cfg(target_os = "windows")]
const WAIT_TIMEOUT_MS: u32 = 15_000;
#[cfg(target_os = "windows")]
const ERROR_CANCELLED_CODE: u32 = 1223;
#[cfg(target_os = "windows")]
const UAC_ERROR_LOG_FILE: &str = "mioclip-uac-update-error.log";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ElevatedUpdateArgs {
    pub archive: PathBuf,
    pub install_dir: PathBuf,
    pub exe_name: String,
    pub wait_pid: u32,
    pub sha256: String,
    pub version: Option<String>,
}

/// Quotes a single argument following Windows `CommandLineToArgvW` rules.
pub fn quote_win_arg(arg: &str) -> String {
    let needs_quotes = arg.is_empty() || arg.bytes().any(|b| matches!(b, b' ' | b'\t' | b'"'));
    if !needs_quotes {
        return arg.to_owned();
    }
    let mut out = String::with_capacity(arg.len() + 2);
    out.push('"');
    let mut backslashes = 0usize;
    for ch in arg.chars() {
        match ch {
            '\\' => {
                backslashes += 1;
            }
            '"' => {
                for _ in 0..(backslashes * 2 + 1) {
                    out.push('\\');
                }
                out.push('"');
                backslashes = 0;
            }
            _ => {
                for _ in 0..backslashes {
                    out.push('\\');
                }
                out.push(ch);
                backslashes = 0;
            }
        }
    }
    for _ in 0..(backslashes * 2) {
        out.push('\\');
    }
    out.push('"');
    out
}

/// Formats command-line parameters for the elevated updater helper process.
pub fn format_elevated_args(args: &ElevatedUpdateArgs) -> String {
    let mut parts = vec![
        ELEVATED_UPDATE_FLAG.to_owned(),
        "--archive".to_owned(),
        quote_win_arg(&args.archive.to_string_lossy()),
        "--install-dir".to_owned(),
        quote_win_arg(&args.install_dir.to_string_lossy()),
        "--exe-name".to_owned(),
        quote_win_arg(&args.exe_name),
        "--wait-pid".to_owned(),
        args.wait_pid.to_string(),
        "--sha256".to_owned(),
        quote_win_arg(&args.sha256),
    ];
    if let Some(version) = &args.version
        && !version.is_empty()
    {
        parts.push("--version".to_owned());
        parts.push(quote_win_arg(version));
    }
    parts.join(" ")
}

/// Parses `--apply-elevated-update` arguments from an argv slice.
/// Returns `Ok(None)` when `ELEVATED_UPDATE_FLAG` is absent.
pub fn parse_elevated_args(raw_args: &[OsString]) -> Result<Option<ElevatedUpdateArgs>, String> {
    if !raw_args
        .iter()
        .any(|a| a.to_string_lossy() == ELEVATED_UPDATE_FLAG)
    {
        return Ok(None);
    }

    let mut archive: Option<PathBuf> = None;
    let mut install_dir: Option<PathBuf> = None;
    let mut exe_name: Option<String> = None;
    let mut wait_pid: Option<u32> = None;
    let mut sha256: Option<String> = None;
    let mut version: Option<String> = None;

    let mut i = 0;
    while i < raw_args.len() {
        let token = raw_args[i].to_string_lossy();
        match token.as_ref() {
            ELEVATED_UPDATE_FLAG => {}
            "--archive" => {
                i += 1;
                let val = raw_args
                    .get(i)
                    .ok_or_else(|| "missing value for --archive".to_owned())?;
                archive = Some(PathBuf::from(val));
            }
            "--install-dir" => {
                i += 1;
                let val = raw_args
                    .get(i)
                    .ok_or_else(|| "missing value for --install-dir".to_owned())?;
                install_dir = Some(PathBuf::from(val));
            }
            "--exe-name" => {
                i += 1;
                let val = raw_args
                    .get(i)
                    .ok_or_else(|| "missing value for --exe-name".to_owned())?;
                let s = val.to_string_lossy().into_owned();
                if s.is_empty() || s.contains(['/', '\\']) || s == "." || s == ".." {
                    return Err(format!("invalid --exe-name: {s}"));
                }
                exe_name = Some(s);
            }
            "--wait-pid" => {
                i += 1;
                let val = raw_args
                    .get(i)
                    .ok_or_else(|| "missing value for --wait-pid".to_owned())?;
                let pid = val
                    .to_string_lossy()
                    .parse::<u32>()
                    .map_err(|e| format!("invalid --wait-pid: {e}"))?;
                wait_pid = Some(pid);
            }
            "--sha256" => {
                i += 1;
                let val = raw_args
                    .get(i)
                    .ok_or_else(|| "missing value for --sha256".to_owned())?;
                sha256 = Some(val.to_string_lossy().into_owned());
            }
            "--version" => {
                i += 1;
                let val = raw_args
                    .get(i)
                    .ok_or_else(|| "missing value for --version".to_owned())?;
                let s = val.to_string_lossy().into_owned();
                if !s.is_empty() {
                    version = Some(s);
                }
            }
            _ => {}
        }
        i += 1;
    }

    Ok(Some(ElevatedUpdateArgs {
        archive: archive.ok_or_else(|| "missing --archive".to_owned())?,
        install_dir: install_dir.ok_or_else(|| "missing --install-dir".to_owned())?,
        exe_name: exe_name.ok_or_else(|| "missing --exe-name".to_owned())?,
        wait_pid: wait_pid.ok_or_else(|| "missing --wait-pid".to_owned())?,
        sha256: sha256.ok_or_else(|| "missing --sha256".to_owned())?,
        version,
    }))
}

/// Verifies `install_dir/nsh/app.json` identifies this installation as MioClip.
pub fn validate_mioclip_install_dir(install_dir: &Path) -> Result<(), String> {
    let app_json_path = install_dir.join("nsh").join("app.json");
    let raw = fs::read_to_string(&app_json_path)
        .map_err(|e| format!("cannot read {}: {e}", app_json_path.display()))?;
    let val: serde_json::Value = serde_json::from_str(&raw)
        .map_err(|e| format!("invalid {}: {e}", app_json_path.display()))?;
    let id = val.get("id").and_then(|v| v.as_str()).unwrap_or_default();
    if id != MIOCLIP_APP_ID {
        return Err(format!(
            "refusing to update non-MioClip directory (id={id:?})"
        ));
    }
    Ok(())
}

/// Computes the lowercase hex SHA-256 digest of `path` using a 64 KiB buffer.
pub fn compute_file_sha256(path: &Path) -> Result<String, String> {
    let mut file = fs::File::open(path).map_err(|e| format!("cannot open archive: {e}"))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|e| format!("cannot read archive: {e}"))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(digest.len() * 2);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{b:02x}");
    }
    Ok(hex)
}

/// Re-verifies the archive SHA-256 before elevated extraction to prevent TOCTOU tampering.
pub fn verify_file_sha256(archive: &Path, expected_sha256: &str) -> Result<(), String> {
    let expected = expected_sha256.trim().to_ascii_lowercase();
    if expected.is_empty() {
        return Err("missing expected sha256 digest".to_owned());
    }
    let actual = compute_file_sha256(archive)?;
    if actual != expected {
        return Err(format!(
            "archive sha256 mismatch (expected {expected}, got {actual})"
        ));
    }
    Ok(())
}

/// Pure core of the elevated update: validates target identity, verifies SHA-256,
/// swaps files via `nsh_updater`, removes leftovers, and deletes the archive.
pub fn apply_elevated_update_core(
    install_dir: &Path,
    exe_name: &str,
    archive: &Path,
    expected_sha256: &str,
) -> Result<PathBuf, String> {
    validate_mioclip_install_dir(install_dir)?;
    verify_file_sha256(archive, expected_sha256)?;
    let target_exe = install_dir.join(exe_name);
    let inst = Installation::directory(install_dir, &target_exe)
        .ok_or_else(|| "invalid installation layout".to_owned())?;
    inst.remove_leftovers();
    let new_exe = inst.install(archive).map_err(|e| e.to_string())?;
    inst.remove_leftovers();
    let _ = fs::remove_file(archive);
    Ok(new_exe)
}

/// Extracts `<pid>` from a staging directory name shaped `mioclip-uac-update-<pid>-<rest>`.
fn parse_uac_stage_pid(dir_name: &str) -> Option<u32> {
    let rest = dir_name.strip_prefix(UAC_STAGE_PREFIX)?;
    let (pid_str, _) = rest.split_once('-')?;
    pid_str.parse::<u32>().ok()
}

/// Removes stale `mioclip-uac-update-<pid>-*` directories under `temp_root`
/// when `pid != current_pid` and `is_exited(pid)` returns `true`.
pub fn cleanup_stale_uac_staging_dirs_in(
    temp_root: &Path,
    current_pid: u32,
    is_exited: impl Fn(u32) -> bool,
) {
    let Ok(entries) = fs::read_dir(temp_root) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if let Some(pid) = parse_uac_stage_pid(&name_str)
            && pid != current_pid
            && is_exited(pid)
        {
            let _ = fs::remove_dir_all(&path);
        }
    }
}

#[cfg(target_os = "windows")]
mod win {
    use super::*;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};
    use windows::{
        Win32::{
            Foundation::{
                CloseHandle, ERROR_CANCELLED, ERROR_INVALID_PARAMETER, ERROR_SUCCESS, GetLastError,
                HANDLE, STILL_ACTIVE,
            },
            Security::{
                DuplicateTokenEx, SecurityImpersonation, TOKEN_ADJUST_DEFAULT,
                TOKEN_ADJUST_SESSIONID, TOKEN_ASSIGN_PRIMARY, TOKEN_DUPLICATE, TOKEN_QUERY,
                TokenPrimary,
            },
            System::{
                Registry::{
                    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_SET_VALUE, REG_SZ,
                    RegCloseKey, RegOpenKeyExW, RegSetValueExW,
                },
                Threading::{
                    CREATE_PROCESS_LOGON_FLAGS, CreateProcessWithTokenW, GetExitCodeProcess,
                    LOGON_WITH_PROFILE, OpenProcess, OpenProcessToken, PROCESS_CREATION_FLAGS,
                    PROCESS_INFORMATION, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
                    STARTUPINFOW, WaitForSingleObject,
                },
            },
            UI::{
                Shell::{
                    SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW,
                },
                WindowsAndMessaging::{
                    GetShellWindow, GetWindowThreadProcessId, MB_ICONERROR, MB_OK, MessageBoxW,
                    SW_HIDE,
                },
            },
        },
        core::{HSTRING, PCWSTR},
    };

    struct HandleGuard(HANDLE);

    impl Drop for HandleGuard {
        fn drop(&mut self) {
            if !self.0.is_invalid() && !self.0.0.is_null() {
                // SAFETY: `self.0` is an owned non-null valid Win32 handle.
                unsafe {
                    let _ = CloseHandle(self.0);
                }
            }
        }
    }

    fn is_process_confirmed_exited(pid: u32) -> bool {
        if pid == 0 {
            return false;
        }
        // SAFETY: `OpenProcess` / `GetExitCodeProcess` / `CloseHandle` are guarded by `HandleGuard`.
        unsafe {
            match OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) {
                Ok(handle) => {
                    let _guard = HandleGuard(handle);
                    let mut code = 0u32;
                    GetExitCodeProcess(handle, &mut code).is_ok() && code != STILL_ACTIVE.0 as u32
                }
                Err(err) => err.code() == ERROR_INVALID_PARAMETER.to_hresult(),
            }
        }
    }

    /// Checks whether the current process can both stage beside `root` (via
    /// `inst.can_install()`) and create/remove entries inside `root` itself.
    pub(crate) fn can_write_in_place(root: &Path, inst: &Installation) -> bool {
        if !inst.can_install() {
            return false;
        }
        let probe = root.join(format!(".nsh-updater-probe-{}", std::process::id()));
        if fs::create_dir(&probe).is_err() {
            return false;
        }
        fs::remove_dir(&probe).is_ok()
    }

    pub(crate) fn is_permission_denied(err: &nsh_updater::Error) -> bool {
        if matches!(
            err,
            nsh_updater::Error::Io(io_err) if io_err.kind() == std::io::ErrorKind::PermissionDenied
        ) {
            return true;
        }
        let msg = err.to_string().to_ascii_lowercase();
        msg.contains("os error 5")
            || msg.contains("access is denied")
            || msg.contains("permission denied")
    }

    pub(crate) fn cleanup_stale_uac_staging_dirs() {
        cleanup_stale_uac_staging_dirs_in(
            &std::env::temp_dir(),
            std::process::id(),
            is_process_confirmed_exited,
        );
    }

    /// Stages the helper exe and verified archive into `%TEMP%` and launches
    /// the elevated helper via `ShellExecuteExW("runas")`.
    pub(crate) fn launch_elevated_update(
        current_exe: &Path,
        install_dir: &Path,
        archive: &Path,
        expected_sha256: &str,
        version: Option<&str>,
    ) -> Result<(), String> {
        let exe_name = current_exe
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| "invalid current executable name".to_owned())?
            .to_owned();
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let stage_dir =
            std::env::temp_dir().join(format!("{UAC_STAGE_PREFIX}{}-{nanos}", std::process::id()));
        fs::create_dir_all(&stage_dir)
            .map_err(|e| format!("failed to create UAC staging directory: {e}"))?;

        let helper_exe = stage_dir.join("MioClipUpdater.exe");
        let staged_archive = stage_dir.join("update.zip");
        if let Err(e) =
            fs::copy(current_exe, &helper_exe).and_then(|_| fs::copy(archive, &staged_archive))
        {
            let _ = fs::remove_dir_all(&stage_dir);
            return Err(format!("failed to stage elevated update: {e}"));
        }

        let args = ElevatedUpdateArgs {
            archive: staged_archive,
            install_dir: install_dir.to_path_buf(),
            exe_name,
            wait_pid: std::process::id(),
            sha256: expected_sha256.to_owned(),
            version: version.map(str::to_owned),
        };
        let params_w = HSTRING::from(format_elevated_args(&args));
        let verb_w = HSTRING::from("runas");
        let file_w = HSTRING::from(helper_exe.as_os_str());
        let cwd_w = HSTRING::from(stage_dir.as_os_str());

        let mut sei = SHELLEXECUTEINFOW {
            cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_NOASYNC | SEE_MASK_NOCLOSEPROCESS,
            lpVerb: PCWSTR(verb_w.as_ptr()),
            lpFile: PCWSTR(file_w.as_ptr()),
            lpParameters: PCWSTR(params_w.as_ptr()),
            lpDirectory: PCWSTR(cwd_w.as_ptr()),
            nShow: SW_HIDE.0,
            ..Default::default()
        };

        // SAFETY: all `HSTRING` buffers outlive the synchronous `ShellExecuteExW` call.
        let res = unsafe { ShellExecuteExW(&mut sei) };
        let inst_code = sei.hInstApp.0 as isize;
        if let Err(err) = res {
            let last_err = unsafe { GetLastError() };
            let _ = fs::remove_dir_all(&stage_dir);
            if last_err == ERROR_CANCELLED || err.code() == ERROR_CANCELLED.to_hresult() {
                return Err(crate::i18n::t(
                    "Administrator permission is required to complete the update.",
                ));
            }
            return Err(format!("failed to launch elevated updater: {err}"));
        }
        if inst_code <= 32 {
            let last_err = unsafe { GetLastError() };
            let _ = fs::remove_dir_all(&stage_dir);
            if last_err == ERROR_CANCELLED || last_err.0 == ERROR_CANCELLED_CODE {
                return Err(crate::i18n::t(
                    "Administrator permission is required to complete the update.",
                ));
            }
            return Err(format!(
                "failed to launch elevated updater (code={inst_code})"
            ));
        }

        if !sei.hProcess.is_invalid() && !sei.hProcess.0.is_null() {
            let _guard = HandleGuard(sei.hProcess);
        }
        Ok(())
    }

    fn update_uninstall_key_version(root: HKEY, version: &str) {
        let subkey_w = HSTRING::from(INNO_UNINSTALL_SUBKEY);
        let value_name_w = HSTRING::from("DisplayVersion");
        let data: Vec<u8> = version
            .encode_utf16()
            .chain(std::iter::once(0))
            .flat_map(u16::to_le_bytes)
            .collect();
        let mut key = HKEY::default();
        // SAFETY: `subkey_w` is null-terminated and lives across `RegOpenKeyExW`.
        let open_err = unsafe {
            RegOpenKeyExW(
                root,
                PCWSTR(subkey_w.as_ptr()),
                None,
                KEY_SET_VALUE,
                &mut key,
            )
        };
        if open_err != ERROR_SUCCESS {
            return;
        }
        // SAFETY: `key` is a valid opened registry key and `data` is UTF-16LE null-terminated.
        unsafe {
            let _ = RegSetValueExW(
                key,
                PCWSTR(value_name_w.as_ptr()),
                None,
                REG_SZ,
                Some(&data),
            );
            let _ = RegCloseKey(key);
        }
    }

    /// Updates Inno Setup's `DisplayVersion` registry value if the uninstall key exists.
    pub(crate) fn update_inno_uninstall_version_best_effort(version: &str) {
        if version.trim().is_empty() {
            return;
        }
        update_uninstall_key_version(HKEY_LOCAL_MACHINE, version.trim());
        update_uninstall_key_version(HKEY_CURRENT_USER, version.trim());
    }

    fn wait_for_parent_exit(pid: u32) {
        if pid == 0 {
            return;
        }
        // SAFETY: `OpenProcess` handle is closed by `HandleGuard` after waiting.
        unsafe {
            if let Ok(handle) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) {
                let _guard = HandleGuard(handle);
                let _ = WaitForSingleObject(handle, WAIT_TIMEOUT_MS);
            }
        }
        std::thread::sleep(Duration::from_millis(250));
    }

    fn try_spawn_with_shell_token(exe: &Path) -> bool {
        // SAFETY: every acquired Win32 handle is wrapped in `HandleGuard`.
        unsafe {
            let shell_hwnd = GetShellWindow();
            if shell_hwnd.0.is_null() {
                return false;
            }
            let mut shell_pid = 0u32;
            GetWindowThreadProcessId(shell_hwnd, Some(&mut shell_pid));
            if shell_pid == 0 {
                return false;
            }
            let Ok(shell_proc) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, shell_pid)
            else {
                return false;
            };
            let _proc_guard = HandleGuard(shell_proc);

            let mut shell_token = HANDLE::default();
            if OpenProcessToken(shell_proc, TOKEN_DUPLICATE, &mut shell_token).is_err() {
                return false;
            }
            let _shell_token_guard = HandleGuard(shell_token);

            let mut primary_token = HANDLE::default();
            let desired = TOKEN_ASSIGN_PRIMARY
                | TOKEN_DUPLICATE
                | TOKEN_QUERY
                | TOKEN_ADJUST_DEFAULT
                | TOKEN_ADJUST_SESSIONID;
            if DuplicateTokenEx(
                shell_token,
                desired,
                None,
                SecurityImpersonation,
                TokenPrimary,
                &mut primary_token,
            )
            .is_err()
            {
                return false;
            }
            let _primary_guard = HandleGuard(primary_token);

            let exe_w = HSTRING::from(exe.as_os_str());
            let cwd_w = exe.parent().map(|p| HSTRING::from(p.as_os_str()));
            let cwd_ptr = cwd_w
                .as_ref()
                .map_or(PCWSTR::null(), |s| PCWSTR(s.as_ptr()));
            let si = STARTUPINFOW {
                cb: std::mem::size_of::<STARTUPINFOW>() as u32,
                ..Default::default()
            };
            let mut pi = PROCESS_INFORMATION::default();
            if CreateProcessWithTokenW(
                primary_token,
                CREATE_PROCESS_LOGON_FLAGS(LOGON_WITH_PROFILE.0),
                PCWSTR(exe_w.as_ptr()),
                None,
                PROCESS_CREATION_FLAGS(0),
                None,
                cwd_ptr,
                &si,
                &mut pi,
            )
            .is_err()
            {
                return false;
            }
            let _hproc = HandleGuard(pi.hProcess);
            let _hthread = HandleGuard(pi.hThread);
            true
        }
    }

    fn relaunch_unelevated(exe: &Path) {
        if try_spawn_with_shell_token(exe) {
            return;
        }
        if std::process::Command::new("explorer.exe")
            .arg(exe)
            .spawn()
            .is_ok()
        {
            return;
        }
        let _ = std::process::Command::new(exe).spawn();
    }

    fn write_error_log(msg: &str) {
        let log_path = std::env::temp_dir().join(UAC_ERROR_LOG_FILE);
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let _ = fs::write(log_path, format!("[{ts}] {msg}\n"));
    }

    fn show_error_box(msg: &str) {
        let text_w = HSTRING::from(msg);
        let caption_w = HSTRING::from("MioClip Update");
        // SAFETY: both `HSTRING` buffers remain valid across `MessageBoxW`.
        unsafe {
            let _ = MessageBoxW(
                None,
                PCWSTR(text_w.as_ptr()),
                PCWSTR(caption_w.as_ptr()),
                MB_OK | MB_ICONERROR,
            );
        }
    }

    /// Runs the elevated self-update CLI mode when invoked with `--apply-elevated-update`.
    /// Returns `Some(exit_code)` if this process was launched as the elevated helper.
    pub fn maybe_run_elevated_update_cli() -> Option<i32> {
        let raw_args: Vec<OsString> = std::env::args_os().skip(1).collect();
        let args = match parse_elevated_args(&raw_args) {
            Ok(Some(args)) => args,
            Ok(None) => return None,
            Err(err) => {
                let msg = format!("MioClip update failed: {err}");
                write_error_log(&msg);
                show_error_box(&msg);
                return Some(1);
            }
        };

        wait_for_parent_exit(args.wait_pid);

        match apply_elevated_update_core(
            &args.install_dir,
            &args.exe_name,
            &args.archive,
            &args.sha256,
        ) {
            Ok(new_exe) => {
                if let Some(version) = &args.version {
                    update_inno_uninstall_version_best_effort(version);
                }
                relaunch_unelevated(&new_exe);
                Some(0)
            }
            Err(err) => {
                let msg = format!("MioClip update failed: {err}");
                write_error_log(&msg);
                show_error_box(&msg);
                let existing = args.install_dir.join(&args.exe_name);
                if existing.is_file() {
                    relaunch_unelevated(&existing);
                }
                Some(1)
            }
        }
    }
}

#[cfg(target_os = "windows")]
pub use win::maybe_run_elevated_update_cli;
#[cfg(target_os = "windows")]
pub(crate) use win::{
    can_write_in_place, cleanup_stale_uac_staging_dirs, is_permission_denied,
    launch_elevated_update, update_inno_uninstall_version_best_effort,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn elevated_args_roundtrip_handles_spaces_quotes_and_backslashes() {
        let args = ElevatedUpdateArgs {
            archive: PathBuf::from(r"C:\Users\Test User\AppData\Local\Temp\update file.zip"),
            install_dir: PathBuf::from(r"C:\Program Files\MioClip"),
            exe_name: "MioClip.exe".to_owned(),
            wait_pid: 42_123,
            sha256: "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef".to_owned(),
            version: Some("0.8.1".to_owned()),
        };
        let formatted = format_elevated_args(&args);
        assert!(formatted.contains(r#""C:\Program Files\MioClip""#));
        assert!(formatted.contains(r#""C:\Users\Test User\AppData\Local\Temp\update file.zip""#));

        // Simulate `CommandLineToArgvW` splitting back into argv tokens.
        let raw_tokens: Vec<OsString> = vec![
            ELEVATED_UPDATE_FLAG.into(),
            "--archive".into(),
            args.archive.clone().into(),
            "--install-dir".into(),
            args.install_dir.clone().into(),
            "--exe-name".into(),
            args.exe_name.clone().into(),
            "--wait-pid".into(),
            args.wait_pid.to_string().into(),
            "--sha256".into(),
            args.sha256.clone().into(),
            "--version".into(),
            "0.8.1".into(),
        ];
        assert_eq!(parse_elevated_args(&raw_tokens).unwrap(), Some(args));
        assert_eq!(
            parse_elevated_args(&[OsString::from("--normal-flag")]).unwrap(),
            None
        );
        assert_eq!(quote_win_arg(r#"a\b\"c\"#), r#""a\b\\\"c\\""#);
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn apply_elevated_update_core_validates_target_verifies_sha256_and_preserves_inno_uninstaller()
    {
        use std::io::Write as _;
        let dir = tempfile::tempdir().unwrap();
        let install_dir = dir.path().join("MioClip");
        let assets_dir = install_dir.join("nsh/assets");
        fs::create_dir_all(&assets_dir).unwrap();

        let exe_path = install_dir.join("MioClip.exe");
        fs::write(&exe_path, b"old-exe-v080").unwrap();
        fs::write(install_dir.join("unins000.exe"), b"inno-unins-exe").unwrap();
        fs::write(install_dir.join("unins000.dat"), b"inno-unins-dat").unwrap();
        fs::write(
            install_dir.join("nsh/app.json"),
            br#"{"name":"MioClip","id":"com.unifan.mioclip","version":"0.8.0"}"#,
        )
        .unwrap();
        fs::write(
            assets_dir.join("nsh-updater.json"),
            br#"{"id":"com.unifan.mioclip","version":"0.8.0"}"#,
        )
        .unwrap();

        let zip_path = dir.path().join("update.zip");
        {
            let file = fs::File::create(&zip_path).unwrap();
            let mut zip = zip::ZipWriter::new(file);
            let opts = zip::write::SimpleFileOptions::default();
            zip.start_file("MioClip/MioClip.exe", opts).unwrap();
            zip.write_all(b"new-exe-v081").unwrap();
            zip.start_file("MioClip/nsh/app.json", opts).unwrap();
            zip.write_all(br#"{"name":"MioClip","id":"com.unifan.mioclip","version":"0.8.1"}"#)
                .unwrap();
            zip.start_file("MioClip/nsh/assets/nsh-updater.json", opts)
                .unwrap();
            zip.write_all(br#"{"id":"com.unifan.mioclip","version":"0.8.1"}"#)
                .unwrap();
            zip.finish().unwrap();
        }
        let good_sha = compute_file_sha256(&zip_path).unwrap();

        // Wrong SHA-256 must fail without touching the installed executable.
        let err = apply_elevated_update_core(&install_dir, "MioClip.exe", &zip_path, "deadbeef")
            .unwrap_err();
        assert!(err.contains("mismatch"), "unexpected error: {err}");
        assert_eq!(fs::read(&exe_path).unwrap(), b"old-exe-v080");

        // Non-MioClip target directory must be rejected.
        let foreign_dir = dir.path().join("OtherApp");
        fs::create_dir_all(foreign_dir.join("nsh")).unwrap();
        fs::write(
            foreign_dir.join("nsh/app.json"),
            br#"{"id":"com.other.app"}"#,
        )
        .unwrap();
        let err = apply_elevated_update_core(&foreign_dir, "MioClip.exe", &zip_path, &good_sha)
            .unwrap_err();
        assert!(err.contains("non-MioClip"), "unexpected error: {err}");

        // Valid elevated update replaces MioClip.exe, preserves Inno uninstaller, removes archive.
        let new_exe =
            apply_elevated_update_core(&install_dir, "MioClip.exe", &zip_path, &good_sha).unwrap();
        assert_eq!(new_exe, exe_path);
        assert_eq!(fs::read(&exe_path).unwrap(), b"new-exe-v081");
        assert_eq!(
            fs::read(install_dir.join("unins000.exe")).unwrap(),
            b"inno-unins-exe"
        );
        assert_eq!(
            fs::read(install_dir.join("unins000.dat")).unwrap(),
            b"inno-unins-dat"
        );
        assert!(
            fs::read_to_string(install_dir.join("nsh/app.json"))
                .unwrap()
                .contains("0.8.1")
        );
        assert!(!zip_path.exists());
    }

    #[test]
    fn cleanup_stale_uac_staging_dirs_only_removes_other_pid_mioclip_dirs() {
        let dir = tempfile::tempdir().unwrap();
        let my_dir = dir.path().join(format!("{UAC_STAGE_PREFIX}100-123"));
        let dead_other = dir.path().join(format!("{UAC_STAGE_PREFIX}200-456"));
        let alive_other = dir.path().join(format!("{UAC_STAGE_PREFIX}300-789"));
        let unrelated = dir.path().join("unrelated-dir");
        for p in [&my_dir, &dead_other, &alive_other, &unrelated] {
            fs::create_dir_all(p).unwrap();
        }

        cleanup_stale_uac_staging_dirs_in(dir.path(), 100, |pid| pid == 200);

        assert!(my_dir.exists());
        assert!(!dead_other.exists());
        assert!(alive_other.exists());
        assert!(unrelated.exists());
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn can_write_in_place_succeeds_for_writable_dir_and_rejects_missing_dir() {
        let dir = tempfile::tempdir().unwrap();
        let install_dir = dir.path().join("MioClip");
        fs::create_dir_all(&install_dir).unwrap();
        let exe = install_dir.join("MioClip.exe");
        let inst = Installation::directory(&install_dir, &exe).unwrap();
        assert!(can_write_in_place(&install_dir, &inst));

        let missing = dir.path().join("Missing");
        let missing_inst = Installation::directory(&missing, &missing.join("MioClip.exe")).unwrap();
        assert!(!can_write_in_place(&missing, &missing_inst));
    }
}
