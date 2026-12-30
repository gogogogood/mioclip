//! Windows `mioclip://` URL scheme and `.mioclipextz` / `.miocliprules` file-association
//! registration plus startup deep-link collection.

use std::sync::atomic::{AtomicBool, Ordering};

#[cfg(windows)]
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_OPTION_NON_VOLATILE, REG_SZ, REG_VALUE_TYPE,
    RegCloseKey, RegCreateKeyExW, RegQueryValueExW, RegSetValueExW,
};
#[cfg(windows)]
use windows::Win32::UI::Shell::{SHCNE_ASSOCCHANGED, SHCNF_IDLIST, SHChangeNotify};
#[cfg(windows)]
use windows::core::{HSTRING, PCWSTR, w};

#[cfg(windows)]
const PROTOCOL_ROOT: PCWSTR = w!(r"Software\Classes\mioclip");
#[cfg(windows)]
const PROTOCOL_ICON_KEY: PCWSTR = w!(r"Software\Classes\mioclip\DefaultIcon");
#[cfg(windows)]
const COMMAND_KEY: PCWSTR = w!(r"Software\Classes\mioclip\shell\open\command");

#[cfg(windows)]
const EXT_DOT_KEY: PCWSTR = w!(r"Software\Classes\.mioclipextz");
#[cfg(windows)]
const EXT_PROGID_KEY: PCWSTR = w!(r"Software\Classes\MioClip.Extension");
#[cfg(windows)]
const EXT_ICON_KEY: PCWSTR = w!(r"Software\Classes\MioClip.Extension\DefaultIcon");
#[cfg(windows)]
const EXT_COMMAND_KEY: PCWSTR = w!(r"Software\Classes\MioClip.Extension\shell\open\command");

#[cfg(windows)]
const RULES_DOT_KEY: PCWSTR = w!(r"Software\Classes\.miocliprules");
#[cfg(windows)]
const RULES_PROGID_KEY: PCWSTR = w!(r"Software\Classes\MioClip.Rules");
#[cfg(windows)]
const RULES_ICON_KEY: PCWSTR = w!(r"Software\Classes\MioClip.Rules\DefaultIcon");
#[cfg(windows)]
const RULES_COMMAND_KEY: PCWSTR = w!(r"Software\Classes\MioClip.Rules\shell\open\command");

#[cfg(windows)]
struct RegKey(HKEY);

#[cfg(windows)]
impl RegKey {
    fn create(path: PCWSTR) -> Option<Self> {
        let mut key = HKEY::default();
        let status = unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                path,
                Some(0),
                None,
                REG_OPTION_NON_VOLATILE,
                KEY_READ | KEY_WRITE,
                None,
                &mut key,
                None,
            )
        };
        if status.is_err() {
            tracing::warn!(
                code = status.0,
                "failed to create Windows registry key for protocol/file association"
            );
            return None;
        }
        Some(Self(key))
    }

    fn get_str(&self, name: PCWSTR) -> Option<String> {
        let mut kind = REG_VALUE_TYPE::default();
        let mut len: u32 = 0;
        let status =
            unsafe { RegQueryValueExW(self.0, name, None, Some(&mut kind), None, Some(&mut len)) };
        if status.is_err() || kind != REG_SZ || len < 2 {
            return None;
        }
        let mut buf = vec![0u8; len as usize];
        let status = unsafe {
            RegQueryValueExW(
                self.0,
                name,
                None,
                Some(&mut kind),
                Some(buf.as_mut_ptr()),
                Some(&mut len),
            )
        };
        if status.is_err() || kind != REG_SZ {
            return None;
        }
        let u16s: Vec<u16> = buf[..(len as usize & !1)]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&c| u16::from_le_bytes(c))
            .collect();
        let end = u16s.iter().position(|&c| c == 0).unwrap_or(u16s.len());
        Some(String::from_utf16_lossy(&u16s[..end]))
    }

    fn set_str_if_changed(&self, name: PCWSTR, val: &str) -> bool {
        if self.get_str(name).as_deref() == Some(val) {
            return false;
        }
        let hstr = HSTRING::from(val);
        let bytes: &[u8] =
            unsafe { std::slice::from_raw_parts(hstr.as_ptr() as *const u8, (hstr.len() + 1) * 2) };
        let status = unsafe { RegSetValueExW(self.0, name, None, REG_SZ, Some(bytes)) };
        if status.is_err() {
            tracing::warn!(
                code = status.0,
                "failed to write Windows registry value for protocol/file association"
            );
            return false;
        }
        true
    }
}

#[cfg(windows)]
impl Drop for RegKey {
    fn drop(&mut self) {
        let _ = unsafe { RegCloseKey(self.0) };
    }
}

/// Registers `HKCU\Software\Classes\mioclip` and `.mioclipextz` / `.miocliprules` file
/// associations only when running as packaged `MioClip.exe`.
pub fn register_if_packaged() {
    #[cfg(windows)]
    {
        let Ok(exe) = std::env::current_exe() else {
            return;
        };
        let is_packaged = exe
            .file_stem()
            .and_then(|s| s.to_str())
            .is_some_and(|s| s.eq_ignore_ascii_case("mioclip"));
        if !is_packaged {
            return;
        }

        let exe_path = exe.display().to_string();
        let icon_val = format!("{exe_path},0");
        let open_cmd = format!("\"{exe_path}\" \"%1\"");

        if let Some(root_key) = RegKey::create(PROTOCOL_ROOT) {
            let _ = root_key.set_str_if_changed(PCWSTR::null(), "URL:MioClip Protocol");
            let _ = root_key.set_str_if_changed(w!("URL Protocol"), "");
        }
        if let Some(icon_key) = RegKey::create(PROTOCOL_ICON_KEY) {
            let _ = icon_key.set_str_if_changed(PCWSTR::null(), &icon_val);
        }
        if let Some(cmd_key) = RegKey::create(COMMAND_KEY) {
            let _ = cmd_key.set_str_if_changed(PCWSTR::null(), &open_cmd);
        }

        let mut assoc_changed = false;
        let register_ext = |dot_key: PCWSTR,
                            progid_key: PCWSTR,
                            icon_key: PCWSTR,
                            cmd_key: PCWSTR,
                            progid: &str,
                            description: &str|
         -> bool {
            let mut changed = false;
            if let Some(k) = RegKey::create(dot_key) {
                changed |= k.set_str_if_changed(PCWSTR::null(), progid);
            }
            if let Some(k) = RegKey::create(progid_key) {
                changed |= k.set_str_if_changed(PCWSTR::null(), description);
            }
            if let Some(k) = RegKey::create(icon_key) {
                changed |= k.set_str_if_changed(PCWSTR::null(), &icon_val);
            }
            if let Some(k) = RegKey::create(cmd_key) {
                changed |= k.set_str_if_changed(PCWSTR::null(), &open_cmd);
            }
            changed
        };

        assoc_changed |= register_ext(
            EXT_DOT_KEY,
            EXT_PROGID_KEY,
            EXT_ICON_KEY,
            EXT_COMMAND_KEY,
            "MioClip.Extension",
            "MioClip Extension Package",
        );
        assoc_changed |= register_ext(
            RULES_DOT_KEY,
            RULES_PROGID_KEY,
            RULES_ICON_KEY,
            RULES_COMMAND_KEY,
            "MioClip.Rules",
            "MioClip Rules File",
        );

        if assoc_changed {
            unsafe {
                SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None);
            }
        }
    }
}

/// Drains `mioclip://` URLs or package/rule file paths passed via startup CLI arguments once.
pub fn take_initial_links() -> Vec<String> {
    static TAKEN: AtomicBool = AtomicBool::new(false);
    if TAKEN.swap(true, Ordering::AcqRel) {
        return Vec::new();
    }
    std::env::args()
        .skip(1)
        .filter_map(|arg| {
            let trimmed = arg.trim().trim_matches('"').to_string();
            if trimmed.starts_with("mioclip://") {
                return Some(trimmed);
            }
            let lower = trimmed.to_ascii_lowercase();
            let supported_ext = lower.rsplit_once('.').is_some_and(|(_, ext)| {
                matches!(ext, "mioclipextz" | "popclipextz" | "miocliprules" | "json")
            });
            supported_ext.then_some(trimmed)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn file_associations_cover_mioclipextz_and_miocliprules_only() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..");
        let nsh_json: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(root.join("nsh.json")).unwrap()).unwrap();
        let exts: Vec<&str> = nsh_json["fileTypes"]
            .as_array()
            .expect("fileTypes array")
            .iter()
            .flat_map(|ft| {
                ft["extensions"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|v| v.as_str())
            })
            .collect();
        assert!(exts.contains(&"mioclipextz"), "exts={exts:?}");
        assert!(exts.contains(&"miocliprules"), "exts={exts:?}");
        assert!(!exts.contains(&"popclipextz"), "exts={exts:?}");

        let iss = std::fs::read_to_string(root.join("installer").join("MioClip.iss")).unwrap();
        assert!(iss.contains("ChangesAssociations=yes"));
        assert!(iss.contains(r"Software\Classes\.mioclipextz"));
        assert!(iss.contains("MioClip.Extension"));
        assert!(iss.contains(r"Software\Classes\.miocliprules"));
        assert!(iss.contains("MioClip.Rules"));
        assert!(!iss.contains(".popclipextz"));

        let pkg_macos =
            std::fs::read_to_string(root.join("scripts").join("package-macos.sh")).unwrap();
        assert!(
            pkg_macos
                .lines()
                .filter(|line| line.contains("popclipextz"))
                .all(|line| {
                    let trimmed = line.trim();
                    trimmed.starts_with("assert ") && trimmed.contains("not in")
                }),
            "package-macos.sh must only reference popclipextz in negative assertions"
        );
        assert!(pkg_macos.contains("fileTypes"));
        assert!(pkg_macos.contains("UTExportedTypeDeclarations"));
        assert!(pkg_macos.contains("LSItemContentTypes"));
        assert!(pkg_macos.contains("\"Owner\""));
        assert!(pkg_macos.contains("CFBundleTypeIconFile"));
    }
}
