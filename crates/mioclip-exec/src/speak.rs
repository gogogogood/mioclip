//! Cross-platform built-in TTS (`speak_text`) and online audio playback (`play_audio_url`).
//!
//! Only one clip plays at a time; triggering the exact same text or URL while it
//! is still playing toggles playback off.

use std::{
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::{Mutex, OnceLock},
    time::Duration,
};

const MAX_SPEAK_CHARS: usize = 4_000;
const MAX_AUDIO_BYTES: u64 = 16 * 1024 * 1024;
const AUDIO_TIMEOUT: Duration = Duration::from_secs(10);

struct PlaybackHandle {
    child: Child,
    tag: String,
    temp_file: Option<PathBuf>,
}

fn active_slot() -> &'static Mutex<Option<PlaybackHandle>> {
    static SLOT: OnceLock<Mutex<Option<PlaybackHandle>>> = OnceLock::new();
    SLOT.get_or_init(|| Mutex::new(None))
}

fn cleanup_handle(mut handle: PlaybackHandle) {
    let _ = handle.child.kill();
    let _ = handle.child.wait();
    if let Some(path) = handle.temp_file {
        let _ = std::fs::remove_file(path);
    }
}

/// Stops any active TTS or audio URL playback immediately.
pub fn stop_speaking() {
    let prev = active_slot().lock().ok().and_then(|mut s| s.take());
    if let Some(handle) = prev {
        cleanup_handle(handle);
    }
}

/// Returns `true` if a TTS utterance or audio clip is currently playing.
pub fn is_speaking() -> bool {
    let mut guard = match active_slot().lock() {
        Ok(g) => g,
        Err(_) => return false,
    };
    if let Some(existing) = guard.as_mut() {
        if matches!(existing.child.try_wait(), Ok(None)) {
            return true;
        }
        if let Some(done) = guard.take() {
            cleanup_handle(done);
        }
    }
    false
}

fn normalize_audio_ext(raw: &str) -> Option<&'static str> {
    let ext = raw.trim().trim_start_matches('.').to_ascii_lowercase();
    match ext.as_str() {
        "mp3" => Some("mp3"),
        "wav" => Some("wav"),
        "ogg" => Some("ogg"),
        "m4a" => Some("m4a"),
        "aac" => Some("aac"),
        "flac" => Some("flac"),
        "wma" => Some("wma"),
        "aiff" => Some("aiff"),
        "caf" => Some("caf"),
        _ => None,
    }
}

fn spawn_local_audio_player(
    path: &std::path::Path,
    delete_after_play: bool,
) -> Result<Child, String> {
    #[cfg(windows)]
    let child_res = {
        let mut script = String::from(
            r#"
Add-Type -AssemblyName PresentationCore
$p = New-Object System.Windows.Media.MediaPlayer
$p.Open([Uri]$env:MIOCLIP_AUDIO_FILE)
$sw = [System.Diagnostics.Stopwatch]::StartNew()
while (-not $p.NaturalDuration.HasTimeSpan -and $sw.ElapsedMilliseconds -lt 3000) { Start-Sleep -Milliseconds 50 }
$p.Play()
Start-Sleep -Milliseconds 120
$maxMs = if ($p.NaturalDuration.HasTimeSpan) { [Math]::Min(60000, [int]$p.NaturalDuration.TimeSpan.TotalMilliseconds + 500) } else { 15000 }
Start-Sleep -Milliseconds $maxMs
$p.Close()
"#,
        );
        if delete_after_play {
            script.push_str(
                "Remove-Item -LiteralPath $env:MIOCLIP_AUDIO_FILE -Force -ErrorAction SilentlyContinue\n",
            );
        }
        let mut cmd = Command::new("powershell.exe");
        cmd.args(["-NoProfile", "-NonInteractive", "-Command", &script])
            .env("MIOCLIP_AUDIO_FILE", path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        apply_no_window(&mut cmd);
        cmd.spawn()
    };

    #[cfg(target_os = "macos")]
    let child_res = {
        let _ = delete_after_play;
        Command::new("afplay")
            .arg(path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
    };

    #[cfg(target_os = "linux")]
    let child_res = {
        let _ = delete_after_play;
        Command::new("ffplay")
            .args(["-nodisp", "-autoexit", "-loglevel", "quiet"])
            .arg(path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .or_else(|_| {
                Command::new("aplay")
                    .arg(path)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn()
            })
    };

    child_res.map_err(|e| format!("音频播放失败: {e}"))
}

/// Returns `true` if `tag` was already actively playing and has been toggled off.
fn toggle_or_stop(tag: &str) -> bool {
    let mut guard = match active_slot().lock() {
        Ok(g) => g,
        Err(_) => return false,
    };
    if let Some(mut existing) = guard.take() {
        let still_running = matches!(existing.child.try_wait(), Ok(None));
        let same_tag = existing.tag == tag;
        cleanup_handle(existing);
        if still_running && same_tag {
            return true;
        }
    }
    false
}

#[cfg(windows)]
fn apply_no_window(cmd: &mut Command) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    cmd.creation_flags(CREATE_NO_WINDOW);
}

/// Speaks `text` using the OS native TTS engine (passing user text safely via env/argv).
pub fn speak_text(text: &str, lang: Option<&str>) -> Result<(), String> {
    let trimmed: String = text.trim().chars().take(MAX_SPEAK_CHARS).collect();
    if trimmed.is_empty() {
        return Err("没有可朗读的文本".into());
    }
    let tag = format!("tts:{}:{trimmed}", lang.unwrap_or(""));
    if toggle_or_stop(&tag) {
        return Ok(());
    }

    #[cfg(windows)]
    let child = {
        let script = r#"
Add-Type -AssemblyName System.Speech
$s = New-Object System.Speech.Synthesis.SpeechSynthesizer
$lang = $env:MIOCLIP_SPEAK_LANG
if ($lang) {
    try {
        $v = $s.GetInstalledVoices() | Where-Object { $_.VoiceInfo.Culture.Name -like "$lang*" } | Select-Object -First 1
        if (-not $v -and $lang -match '^([a-zA-Z]+)[-_]') {
            $base = $Matches[1]
            $v = $s.GetInstalledVoices() | Where-Object { $_.VoiceInfo.Culture.Name -like "$base*" } | Select-Object -First 1
        }
        if ($v) { $s.SelectVoice($v.VoiceInfo.Name) }
    } catch {}
}
$s.Speak($env:MIOCLIP_SPEAK_TEXT)
"#;
        let mut cmd = Command::new("powershell.exe");
        cmd.args(["-NoProfile", "-NonInteractive", "-Command", script])
            .env("MIOCLIP_SPEAK_TEXT", &trimmed)
            .env("MIOCLIP_SPEAK_LANG", lang.unwrap_or("").trim())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        apply_no_window(&mut cmd);
        cmd.spawn().map_err(|e| format!("无法启动语音引擎: {e}"))?
    };

    #[cfg(target_os = "macos")]
    let child = {
        let mut cmd = Command::new("say");
        cmd.arg("--")
            .arg(&trimmed)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        cmd.spawn().map_err(|e| format!("无法启动 say: {e}"))?
    };

    #[cfg(target_os = "linux")]
    let child = {
        let mut spawned = None;
        for bin in ["espeak-ng", "espeak", "spd-say"] {
            let mut cmd = Command::new(bin);
            cmd.arg("--")
                .arg(&trimmed)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            if let Ok(c) = cmd.spawn() {
                spawned = Some(c);
                break;
            }
        }
        spawned.ok_or_else(|| "未找到可用的 TTS 命令 (espeak-ng / espeak / spd-say)".to_owned())?
    };

    if let Ok(mut guard) = active_slot().lock()
        && let Some(prev) = guard.replace(PlaybackHandle {
            child,
            tag,
            temp_file: None,
        })
    {
        cleanup_handle(prev);
    }
    Ok(())
}

fn infer_audio_ext(url: &str, content_type: &str) -> &'static str {
    let ct = content_type.to_ascii_lowercase();
    if ct.contains("wav") {
        return "wav";
    }
    if ct.contains("ogg") {
        return "ogg";
    }
    if ct.contains("m4a") || ct.contains("mp4") {
        return "m4a";
    }
    if ct.contains("aac") {
        return "aac";
    }
    if ct.contains("flac") {
        return "flac";
    }
    let clean = url.split('?').next().unwrap_or(url).to_ascii_lowercase();
    if let Some((_, ext)) = clean.rsplit_once('.')
        && let Some(norm) = normalize_audio_ext(ext)
    {
        return norm;
    }
    "mp3"
}

/// Plays a local audio file (non-blocking). Never deletes caller-owned files.
pub fn play_audio_file(path: &std::path::Path) -> Result<(), String> {
    if !path.is_file() {
        return Err("音频文件不存在".into());
    }
    let Some(ext) = path.extension().and_then(|s| s.to_str()) else {
        return Err("不支持的音频文件格式".into());
    };
    if normalize_audio_ext(ext).is_none() {
        return Err("不支持的音频文件格式".into());
    }
    let meta = std::fs::metadata(path).map_err(|e| format!("无法读取音频文件信息: {e}"))?;
    if meta.len() == 0 || meta.len() > MAX_AUDIO_BYTES {
        return Err("音频文件为空或超过 16 MB 上限".into());
    }
    let tag = format!("file:{}", path.display());
    if toggle_or_stop(&tag) {
        return Ok(());
    }
    let child = spawn_local_audio_player(path, false)?;
    if let Ok(mut guard) = active_slot().lock()
        && let Some(prev) = guard.replace(PlaybackHandle {
            child,
            tag,
            temp_file: None,
        })
    {
        cleanup_handle(prev);
    }
    Ok(())
}

/// Decodes and plays base64-encoded audio (optionally with a `data:<mime>;base64,` prefix).
pub fn play_audio_base64(base64_data: &str, format: Option<&str>) -> Result<(), String> {
    use base64::Engine as _;
    use sha2::{Digest as _, Sha256};

    let trimmed = base64_data.trim();
    if trimmed.is_empty() {
        return Err("音频数据为空".into());
    }
    let (data_mime, raw_b64) = if let Some(rest) = trimmed.strip_prefix("data:")
        && let Some((meta, payload)) = rest.split_once(";base64,")
    {
        (Some(meta), payload)
    } else {
        (None, trimmed)
    };
    let explicit_fmt = format.map(str::trim).filter(|s| !s.is_empty());
    let ext = if let Some(fmt) = explicit_fmt {
        normalize_audio_ext(fmt).ok_or_else(|| "不支持的音频格式".to_owned())?
    } else if let Some(mime) = data_mime {
        infer_audio_ext("", mime)
    } else {
        "mp3"
    };
    let compact: String = raw_b64
        .chars()
        .filter(|c| !c.is_ascii_whitespace())
        .collect();
    if compact.is_empty() {
        return Err("音频数据为空".into());
    }
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(compact.as_bytes())
        .map_err(|e| format!("无效的 base64 音频数据: {e}"))?;
    if bytes.is_empty() || bytes.len() as u64 > MAX_AUDIO_BYTES {
        return Err("音频数据为空或超过 16 MB 上限".into());
    }
    let digest = Sha256::digest(&bytes);
    let mut hex = String::with_capacity(digest.len() * 2);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{b:02x}");
    }
    let tag = format!("b64:{ext}:{hex}");
    if toggle_or_stop(&tag) {
        return Ok(());
    }
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let temp_path = std::env::temp_dir().join(format!("mioclip-audio-{stamp}.{ext}"));
    std::fs::write(&temp_path, &bytes).map_err(|e| format!("临时音频写入失败: {e}"))?;

    let child = match spawn_local_audio_player(&temp_path, true) {
        Ok(c) => c,
        Err(e) => {
            let _ = std::fs::remove_file(&temp_path);
            return Err(e);
        }
    };
    if let Ok(mut guard) = active_slot().lock()
        && let Some(prev) = guard.replace(PlaybackHandle {
            child,
            tag,
            temp_file: Some(temp_path),
        })
    {
        cleanup_handle(prev);
    }
    Ok(())
}

/// Downloads and plays an `http://` or `https://` audio clip off the UI thread.
pub fn play_audio_url(url: &str) -> Result<(), String> {
    let trimmed = url.trim();
    if !(trimmed.starts_with("http://") || trimmed.starts_with("https://")) {
        return Err("仅支持 http/https 音频链接".into());
    }
    let tag = format!("url:{trimmed}");
    if toggle_or_stop(&tag) {
        return Ok(());
    }

    let agent = crate::http::agent(AUDIO_TIMEOUT, true);
    let mut resp = agent
        .get(trimmed)
        .call()
        .map_err(|e| format!("音频下载失败: {e}"))?;
    let ct = resp
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_owned();
    let ext = infer_audio_ext(trimmed, &ct);

    let mut bytes = Vec::new();
    let mut reader = resp.body_mut().as_reader();
    use std::io::Read as _;
    reader
        .by_ref()
        .take(MAX_AUDIO_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("音频读取失败: {e}"))?;
    if bytes.is_empty() || bytes.len() as u64 > MAX_AUDIO_BYTES {
        return Err("音频文件为空或超过 16 MB 上限".into());
    }

    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let temp_path = std::env::temp_dir().join(format!("mioclip-audio-{stamp}.{ext}"));
    std::fs::write(&temp_path, &bytes).map_err(|e| format!("临时音频写入失败: {e}"))?;

    let child = match spawn_local_audio_player(&temp_path, true) {
        Ok(c) => c,
        Err(e) => {
            let _ = std::fs::remove_file(&temp_path);
            return Err(e);
        }
    };

    if let Ok(mut guard) = active_slot().lock()
        && let Some(prev) = guard.replace(PlaybackHandle {
            child,
            tag,
            temp_file: Some(temp_path),
        })
    {
        cleanup_handle(prev);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_audio_ext_accepts_known_formats() {
        assert_eq!(normalize_audio_ext("mp3"), Some("mp3"));
        assert_eq!(normalize_audio_ext(".WAV"), Some("wav"));
        assert_eq!(normalize_audio_ext(" M4A "), Some("m4a"));
        assert_eq!(normalize_audio_ext("flac"), Some("flac"));
        assert_eq!(normalize_audio_ext("txt"), None);
        assert_eq!(normalize_audio_ext("exe"), None);
        assert_eq!(normalize_audio_ext(""), None);
    }

    #[test]
    fn play_audio_file_validates_inputs() {
        let dir = std::env::temp_dir().join(format!("mioclip_speak_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let missing = dir.join("missing.mp3");
        assert!(play_audio_file(&missing).is_err());

        let txt = dir.join("note.txt");
        std::fs::write(&txt, b"hello").unwrap();
        assert!(play_audio_file(&txt).is_err());

        let empty_mp3 = dir.join("empty.mp3");
        std::fs::write(&empty_mp3, b"").unwrap();
        assert!(play_audio_file(&empty_mp3).is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn play_audio_base64_validates_inputs() {
        assert!(play_audio_base64("", None).is_err());
        assert!(play_audio_base64("   ", Some("mp3")).is_err());
        assert!(play_audio_base64("!!!not-base64!!!", Some("mp3")).is_err());
        assert!(play_audio_base64("SGVsbG8=", Some("exe")).is_err());
    }

    #[test]
    fn stop_and_is_speaking_when_idle() {
        stop_speaking();
        assert!(!is_speaking());
    }
}
