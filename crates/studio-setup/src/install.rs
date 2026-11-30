//! Install / uninstall operations: files, shortcuts and the per-user "Apps" registry entry.
//! Uses only tools that ship with Windows (`reg.exe`, PowerShell) so no extra dependencies.

use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::{env, fs};

pub const APP_NAME: &str = "4P Studio";
pub const APP_EXE: &str = "4P Studio.exe";
pub const UNINSTALL_EXE: &str = "Uninstall 4P Studio.exe";
/// Name used by earlier builds; removed whenever an old install is updated or uninstalled.
const LEGACY_UNINSTALL_EXE: &str = "Uninstall.exe";

const REG_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\4PStudio";
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// zlib-compressed app executable produced by `build.rs`.
static PAYLOAD: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/payload.bin"));

/// Reports `(fraction 0..=1, what is happening)` while a job runs.
pub type Progress<'a> = &'a dyn Fn(f32, &str);

fn hidden(program: &str) -> Command {
    let mut cmd = Command::new(program);
    cmd.creation_flags(CREATE_NO_WINDOW);
    cmd
}


pub fn default_install_dir() -> PathBuf {
    let base = env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(env::temp_dir);
    base.join("Programs").join(APP_NAME)
}

/// True when this executable was started as the uninstaller copy that lives next to the app.
pub fn launched_as_uninstaller() -> bool {
    env::current_exe()
        .ok()
        .and_then(|p| p.file_name().map(|n| n.to_string_lossy().to_ascii_lowercase()))
        .is_some_and(|name| name.starts_with("uninstall"))
}

pub fn dir_of_current_exe() -> Option<PathBuf> {
    let exe = env::current_exe().ok()?;
    let dir = exe.parent()?.to_path_buf();
    dir.join(APP_EXE).exists().then_some(dir)
}

/// Reads `InstallLocation` from the uninstall registry entry, if the app is installed.
pub fn installed_dir() -> Option<PathBuf> {
    let out = hidden("reg")
        .args(["query", REG_KEY, "/v", "InstallLocation"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let line = text.lines().find(|l| l.contains("InstallLocation"))?;
    let value = line.split("REG_SZ").nth(1)?.trim();
    let dir = PathBuf::from(value);
    (!value.is_empty() && dir.join(APP_EXE).exists()).then_some(dir)
}

fn reg_add(name: &str, kind: &str, value: &str) -> Result<(), String> {
    let status = hidden("reg")
        .args(["add", REG_KEY, "/v", name, "/t", kind, "/d", value, "/f"])
        .output()
        .map_err(|e| format!("Could not run reg.exe: {e}"))?;
    if status.status.success() {
        Ok(())
    } else {
        Err(format!("Could not write registry value '{name}'."))
    }
}

/// Runs a small PowerShell script with data passed through environment variables
/// (avoids every quoting problem with unusual folder names).
fn powershell(script: &str, vars: &[(&str, &str)]) -> bool {
    let mut cmd = hidden("powershell");
    cmd.args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", script]);
    for (k, v) in vars {
        cmd.env(k, v);
    }
    cmd.status().map(|s| s.success()).unwrap_or(false)
}

/// (Re)creates a shortcut from scratch so a stale target or icon never survives a reinstall.
fn create_shortcut(special_folder: &str, target: &Path, work_dir: &Path) -> bool {
    powershell(
        "$lnk = Join-Path ([Environment]::GetFolderPath($env:FP_FOLDER)) ($env:FP_NAME + '.lnk'); \
         if (Test-Path -LiteralPath $lnk) { Remove-Item -LiteralPath $lnk -Force }; \
         $s = (New-Object -ComObject WScript.Shell).CreateShortcut($lnk); \
         $s.TargetPath = $env:FP_TARGET; $s.WorkingDirectory = $env:FP_DIR; \
         $s.IconLocation = $env:FP_TARGET + ',0'; $s.Description = $env:FP_NAME; $s.Save()",
        &[
            ("FP_FOLDER", special_folder),
            ("FP_NAME", APP_NAME),
            ("FP_TARGET", &target.display().to_string()),
            ("FP_DIR", &work_dir.display().to_string()),
        ],
    )
}

fn remove_shortcuts() {
    powershell(
        "foreach ($f in 'Desktop','Programs') { \
           $lnk = Join-Path ([Environment]::GetFolderPath($f)) ($env:FP_NAME + '.lnk'); \
           if (Test-Path -LiteralPath $lnk) { Remove-Item -LiteralPath $lnk -Force } }",
        &[("FP_NAME", APP_NAME)],
    );
}

fn same_file(a: &Path, b: &Path) -> bool {
    b.exists() && fs::canonicalize(a).ok() == fs::canonicalize(b).ok()
}

/// Installs (or updates in place) into `dir`.
pub fn install(
    dir: &Path,
    desktop_shortcut: bool,
    start_menu_shortcut: bool,
    progress: Progress,
) -> Result<(), String> {
    if PAYLOAD.is_empty() {
        return Err("This installer was built without the application inside it. Run update.bat to rebuild it.".into());
    }
    if dir.as_os_str().is_empty() || !dir.is_absolute() {
        return Err("Please choose a full folder path (for example C:\\Apps\\4P Studio).".into());
    }

    progress(0.05, "Unpacking 4P Studio...");
    let app_bytes = miniz_oxide::inflate::decompress_to_vec_zlib(PAYLOAD)
        .map_err(|_| "The installer file is damaged. Download or rebuild it and try again.".to_string())?;

    progress(0.3, "Creating the destination folder...");
    fs::create_dir_all(dir).map_err(|e| format!("Could not create {}:\n{e}", dir.display()))?;

    progress(0.4, "Copying 4P Studio.exe...");
    let app_path = dir.join(APP_EXE);
    fs::write(&app_path, &app_bytes).map_err(|e| {
        if app_path.exists() {
            format!("{APP_NAME} seems to be running. Close it and try again.\n({e})")
        } else {
            format!("Could not write {}:\n{e}", app_path.display())
        }
    })?;

    // The installer doubles as the uninstaller.
    progress(0.6, "Writing the uninstaller...");
    let uninstall_path = dir.join(UNINSTALL_EXE);
    let current = env::current_exe().map_err(|e| format!("Could not locate the installer: {e}"))?;
    if !same_file(&current, &uninstall_path) {
        fs::copy(&current, &uninstall_path)
            .map_err(|e| format!("Could not write {}:\n{e}", uninstall_path.display()))?;
    }
    let legacy = dir.join(LEGACY_UNINSTALL_EXE);
    if !same_file(&current, &legacy) {
        let _ = fs::remove_file(&legacy);
    }

    if desktop_shortcut {
        progress(0.7, "Creating the desktop shortcut...");
        create_shortcut("Desktop", &app_path, dir);
    }
    if start_menu_shortcut {
        progress(0.8, "Adding 4P Studio to the Start menu...");
        create_shortcut("Programs", &app_path, dir);
    }

    progress(0.9, "Registering with Windows...");
    let size_kb = (app_bytes.len() as u64
        + fs::metadata(&uninstall_path).map(|m| m.len()).unwrap_or(0))
        / 1024;
    reg_add("DisplayName", "REG_SZ", APP_NAME)?;
    reg_add("Publisher", "REG_SZ", APP_NAME)?;
    reg_add("InstallLocation", "REG_SZ", &dir.display().to_string())?;
    reg_add("DisplayIcon", "REG_SZ", &app_path.display().to_string())?;
    reg_add(
        "UninstallString",
        "REG_SZ",
        &format!("\"{}\" --uninstall", uninstall_path.display()),
    )?;
    reg_add(
        "QuietUninstallString",
        "REG_SZ",
        &format!("\"{}\" --uninstall --silent", uninstall_path.display()),
    )?;
    reg_add("EstimatedSize", "REG_DWORD", &size_kb.to_string())?;
    reg_add("NoModify", "REG_DWORD", "1")?;
    reg_add("NoRepair", "REG_DWORD", "1")?;
    // Earlier builds listed a version number in Windows Settings; 4P Studio no longer shows one.
    let _ = hidden("reg").args(["delete", REG_KEY, "/v", "DisplayVersion", "/f"]).output();

    progress(1.0, "Done.");
    Ok(())
}

/// Files a running uninstaller cannot delete itself; removed by [`finish_self_delete`]
/// once this process is about to exit.
#[derive(Debug, Clone)]
pub struct SelfDelete {
    files: Vec<PathBuf>,
    dir: PathBuf,
}

/// Removes the app. Only files this installer created are deleted; the folder itself is
/// removed only if it ends up empty, so a badly chosen install folder can never lose data.
pub fn uninstall(dir: &Path, progress: Progress) -> Result<Option<SelfDelete>, String> {
    progress(0.1, "Removing 4P Studio.exe...");
    let app_path = dir.join(APP_EXE);
    if app_path.exists() {
        fs::remove_file(&app_path).map_err(|e| {
            format!("{APP_NAME} seems to be running. Close it and try again.\n({e})")
        })?;
    }

    progress(0.4, "Removing shortcuts...");
    remove_shortcuts();

    progress(0.7, "Removing the entry in Windows Settings...");
    let _ = hidden("reg").args(["delete", REG_KEY, "/f"]).output();

    progress(0.9, "Cleaning up...");
    let current = env::current_exe().ok();
    let mut pending = Vec::new();
    for name in [UNINSTALL_EXE, LEGACY_UNINSTALL_EXE] {
        let path = dir.join(name);
        if !path.exists() {
            continue;
        }
        if current.as_deref().is_some_and(|c| same_file(c, &path)) {
            pending.push(path);
        } else {
            let _ = fs::remove_file(&path);
        }
    }

    progress(1.0, "Done.");
    if pending.is_empty() {
        let _ = fs::remove_dir(dir); // only succeeds when empty
        Ok(None)
    } else {
        Ok(Some(SelfDelete { files: pending, dir: dir.to_path_buf() }))
    }
}

/// A running exe cannot delete itself: hand the last step to a short-lived `cmd.exe` that
/// waits for this process to exit. Call right before exiting.
///
/// It retries every second for up to 30 s (the process can take a moment to let go of its own
/// file) and stops once the uninstaller is gone. `rmdir` without `/s` only ever removes the
/// install folder when it is empty, so nothing the user put there is touched.
pub fn finish_self_delete(job: &SelfDelete) {
    // Never keep the install folder open as our own working directory.
    let _ = env::set_current_dir(env::temp_dir());
    let dir = job.dir.display().to_string();
    let dir = dir.trim_end_matches('\\');
    let mut step = String::from("ping -n 2 127.0.0.1 >nul");
    let mut done = String::new();
    for file in &job.files {
        step.push_str(&format!(" & del /f /q \"{}\" 2>nul", file.display()));
        done.push_str(&format!("if not exist \"{}\" ", file.display()));
    }
    step.push_str(&format!(" & rmdir \"{dir}\" 2>nul"));
    let script = format!("/d /c for /l %i in (1,1,30) do @({step} & {done}exit)");
    let _ = hidden("cmd").raw_arg(script).current_dir(env::temp_dir()).spawn();
}

pub fn launch_app(dir: &Path) {
    let _ = Command::new(dir.join(APP_EXE)).current_dir(dir).spawn();
}
