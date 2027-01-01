use std::collections::HashMap;
use std::ffi::CStr;
use std::fs;
use std::os::raw::{c_char, c_int};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{anyhow, Context, Result};
use base64::Engine;
use libloading::{Library, Symbol};
use parking_lot::RwLock;

use crate::discovery::account_id_hash;
use crate::types::KeyExtractOutcome;

/// 本机数据库密钥保险箱：在 Windows 上通过系统 DPAPI (`CryptProtectData`) 加密存储，
/// 绑定当前登录 Windows 账户，无需用户手动记住或重复输入 64 位十六进制数据库密钥。
pub struct DpapiKeyVault {
    storage_file: PathBuf,
    cache: RwLock<HashMap<String, String>>,
}

impl DpapiKeyVault {
    pub fn new(app_data_dir: &Path) -> Result<Self> {
        fs::create_dir_all(app_data_dir)?;
        let storage_file = app_data_dir.join("db_keys.dpapi.json");
        let existing: HashMap<String, String> = if storage_file.is_file() {
            fs::read_to_string(&storage_file)
                .ok()
                .and_then(|s| serde_json::from_str(&s).ok())
                .unwrap_or_default()
        } else {
            HashMap::new()
        };
        Ok(Self {
            storage_file,
            cache: RwLock::new(existing),
        })
    }

    pub fn has_key(&self, account_root: &Path) -> bool {
        matches!(self.load_key(account_root), Ok(Some(ref k)) if k.len() == 64)
    }

    /// 返回保险箱中已保存的所有候选 64 位密钥（用于在多账号目录下通过 Page 1 HMAC 自动找回匹配密钥）
    pub fn all_saved_keys(&self) -> Vec<String> {
        let values: Vec<String> = self.cache.read().values().cloned().collect();
        let mut out = Vec::new();
        for encoded in values {
            if let Ok(raw) = base64::engine::general_purpose::STANDARD.decode(encoded) {
                if let Ok(plain) = unprotect_bytes(&raw) {
                    if let Ok(s) = String::from_utf8(plain) {
                        let k = s.trim().to_string();
                        if k.len() == 64 && !out.contains(&k) {
                            out.push(k);
                        }
                    }
                }
            }
        }
        out
    }

    pub fn load_key(&self, account_root: &Path) -> Result<Option<String>> {
        let id = account_id_hash(account_root);
        let Some(encoded) = self.cache.read().get(&id).cloned() else {
            return Ok(None);
        };
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(encoded)
            .ok()
            .and_then(|raw| unprotect_bytes(&raw).ok())
            .and_then(|plain| String::from_utf8(plain).ok())
            .map(|s| s.trim().to_string())
            .filter(|k| k.len() == 64 && k.chars().all(|c| c.is_ascii_hexdigit()));
        if decoded.is_none() {
            // 旧 DPAPI 密文在系统密码变更或换机后会失效，自动清理以便重新捕获密钥
            let mut guard = self.cache.write();
            if guard.remove(&id).is_some() {
                if let Ok(serialized) = serde_json::to_string_pretty(&*guard) {
                    let _ = fs::write(&self.storage_file, serialized);
                }
            }
        }
        Ok(decoded)
    }

    pub fn save_key(&self, account_root: &Path, hex_key: &str) -> Result<()> {
        let normalized = hex_key.trim().trim_start_matches("0x").to_ascii_lowercase();
        if normalized.len() != 64 || !normalized.chars().all(|c| c.is_ascii_hexdigit()) {
            return Err(anyhow!("无效的微信数据库密钥格式（需为 64 位十六进制字符串）"));
        }
        let sealed = protect_bytes(normalized.as_bytes())?;
        let encoded = base64::engine::general_purpose::STANDARD.encode(sealed);
        let id = account_id_hash(account_root);
        {
            let mut guard = self.cache.write();
            guard.insert(id, encoded);
            let serialized = serde_json::to_string_pretty(&*guard)?;
            fs::write(&self.storage_file, serialized)?;
        }
        Ok(())
    }
}

#[cfg(windows)]
fn protect_bytes(plain: &[u8]) -> Result<Vec<u8>> {
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{
        CryptProtectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };

    let in_blob = CRYPT_INTEGER_BLOB {
        cbData: plain.len() as u32,
        pbData: plain.as_ptr() as *mut u8,
    };
    let mut out_blob = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: null_mut(),
    };

    // SAFETY: Valid input blob and output struct pointer; freed immediately via LocalFree.
    let ok = unsafe {
        CryptProtectData(
            &in_blob,
            null(),
            null(),
            null_mut(),
            null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out_blob,
        )
    };
    if ok == 0 || out_blob.pbData.is_null() {
        return Err(anyhow!("Windows DPAPI 加密失败"));
    }
    let slice = unsafe { std::slice::from_raw_parts(out_blob.pbData, out_blob.cbData as usize) };
    let vec = slice.to_vec();
    unsafe {
        LocalFree(out_blob.pbData as *mut _);
    }
    Ok(vec)
}

#[cfg(not(windows))]
fn protect_bytes(plain: &[u8]) -> Result<Vec<u8>> {
    Ok(plain.to_vec())
}

#[cfg(windows)]
fn unprotect_bytes(cipher: &[u8]) -> Result<Vec<u8>> {
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{
        CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };

    let in_blob = CRYPT_INTEGER_BLOB {
        cbData: cipher.len() as u32,
        pbData: cipher.as_ptr() as *mut u8,
    };
    let mut out_blob = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: null_mut(),
    };

    // SAFETY: Valid input blob; output buffer owned and freed via LocalFree.
    let ok = unsafe {
        CryptUnprotectData(
            &in_blob,
            null_mut(),
            null(),
            null_mut(),
            null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out_blob,
        )
    };
    if ok == 0 || out_blob.pbData.is_null() {
        return Err(anyhow!("Windows DPAPI 解密失败"));
    }
    let slice = unsafe { std::slice::from_raw_parts(out_blob.pbData, out_blob.cbData as usize) };
    let vec = slice.to_vec();
    unsafe {
        LocalFree(out_blob.pbData as *mut _);
    }
    Ok(vec)
}

#[cfg(not(windows))]
fn unprotect_bytes(cipher: &[u8]) -> Result<Vec<u8>> {
    Ok(cipher.to_vec())
}

/// 枚举当前运行中的微信进程 PID，将微信主进程（父进程非 Weixin.exe 且工作集最大者）排在首位
#[cfg(windows)]
pub fn find_wechat_pids() -> Vec<u32> {
    use std::collections::HashSet;
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };
    use windows_sys::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};

    let mut pairs: Vec<(u32, u32)> = Vec::new();
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot == INVALID_HANDLE_VALUE || snapshot.is_null() {
            return Vec::new();
        }
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;

        if Process32FirstW(snapshot, &mut entry) != 0 {
            loop {
                let nul_pos = entry
                    .szExeFile
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(entry.szExeFile.len());
                let exe_name = String::from_utf16_lossy(&entry.szExeFile[..nul_pos]).to_ascii_lowercase();
                if (exe_name == "weixin.exe" || exe_name == "wechat.exe") && entry.th32ProcessID > 0 {
                    pairs.push((entry.th32ProcessID, entry.th32ParentProcessID));
                }
                if Process32NextW(snapshot, &mut entry) == 0 {
                    break;
                }
            }
        }
        CloseHandle(snapshot);

        let all_set: HashSet<u32> = pairs.iter().map(|(pid, _)| *pid).collect();
        let mut scored: Vec<(u32, bool, usize)> = pairs
            .into_iter()
            .map(|(pid, ppid)| {
                let is_root = !all_set.contains(&ppid);
                let mut ws = 0usize;
                let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
                if !h.is_null() {
                    let mut pmc: PROCESS_MEMORY_COUNTERS = std::mem::zeroed();
                    pmc.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
                    if GetProcessMemoryInfo(h, &mut pmc, pmc.cb) != 0 {
                        ws = pmc.WorkingSetSize;
                    }
                    CloseHandle(h);
                }
                (pid, is_root, ws)
            })
            .collect();

        // 根进程（主进程）绝对优先，其次按内存工作集降序
        scored.sort_by(|a, b| b.1.cmp(&a.1).then(b.2.cmp(&a.2)));
        scored.into_iter().map(|(pid, _, _)| pid).collect()
    }
}

#[cfg(not(windows))]
pub fn find_wechat_pids() -> Vec<u32> {
    Vec::new()
}

pub fn locate_wechat_exe() -> Option<PathBuf> {
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::Threading::{
            OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION,
        };
        for pid in find_wechat_pids() {
            let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if !h.is_null() {
                let mut buf = [0u16; 512];
                let mut sz = buf.len() as u32;
                let ok = QueryFullProcessImageNameW(h, 0, buf.as_mut_ptr(), &mut sz);
                CloseHandle(h);
                if ok != 0 && sz > 0 {
                    let p = PathBuf::from(String::from_utf16_lossy(&buf[..sz as usize]));
                    if p.is_file() {
                        return Some(p);
                    }
                }
            }
        }
    }
    for cand in [
        r"E:\Weixin\Weixin.exe",
        r"D:\Weixin\Weixin.exe",
        r"C:\Program Files\Tencent\Weixin\Weixin.exe",
        r"C:\Program Files (x86)\Tencent\Weixin\Weixin.exe",
    ] {
        let p = PathBuf::from(cand);
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

pub fn auto_extract_and_save_db_key(
    resource_root: &Path,
    account_root: &Path,
    vault: &DpapiKeyVault,
    timeout: Duration,
) -> Result<KeyExtractOutcome> {
    extract_db_key_interactive(resource_root, account_root, vault, timeout, false, |_| {})
}

pub fn extract_db_key_interactive<F: FnMut(String)>(
    resource_root: &Path,
    account_root: &Path,
    vault: &DpapiKeyVault,
    timeout: Duration,
    restart_wechat_first: bool,
    mut on_progress: F,
) -> Result<KeyExtractOutcome> {
    let dll_candidates = [
        resource_root.join("key").join("win32").join("x64").join("wx_key.dll"),
        resource_root.join("wx_key.dll"),
    ];
    let dll_path = dll_candidates
        .iter()
        .find(|p| p.is_file())
        .ok_or_else(|| anyhow!("未找到 wx_key.dll: {:?}", dll_candidates[0]))?;

    prepend_dll_search_dirs(resource_root, dll_path.parent());

    if restart_wechat_first {
        let wx_exe = locate_wechat_exe()
            .ok_or_else(|| anyhow!("未找到 Weixin.exe 路径，请先手动打开微信停留在登录界面"))?;
        on_progress(format!("正在重启微信客户端 ({})...", wx_exe.display()));
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            let _ = std::process::Command::new("taskkill")
                .args(["/F", "/IM", "Weixin.exe"])
                .creation_flags(0x0800_0000)
                .output();
        }
        std::thread::sleep(Duration::from_millis(900));
        let _ = std::process::Command::new(&wx_exe).spawn();
        on_progress("已拉起微信登录窗口，等待主进程组件就绪...".to_string());
        std::thread::sleep(Duration::from_millis(2400));
    }

    let deadline = Instant::now() + timeout;
    let mut logs = Vec::new();

    unsafe {
        let lib = Library::new(dll_path)
            .with_context(|| format!("加载 wx_key.dll 失败 ({})", dll_path.display()))?;
        let init_hook: Symbol<unsafe extern "C" fn(u32) -> bool> = lib.get(b"InitializeHook\0")?;
        let poll_key: Symbol<unsafe extern "C" fn(*mut c_char, c_int) -> bool> =
            lib.get(b"PollKeyData\0")?;
        let get_status: Symbol<unsafe extern "C" fn(*mut c_char, c_int, *mut c_int) -> bool> =
            lib.get(b"GetStatusMessage\0")?;
        let cleanup_hook: Symbol<unsafe extern "C" fn() -> bool> = lib.get(b"CleanupHook\0")?;
        let get_last_err: Symbol<unsafe extern "C" fn() -> *const c_char> =
            lib.get(b"GetLastErrorMsg\0")?;

        let mut hooked_pid: Option<u32> = None;
        let mut key_buf = [0u8; 128];
        let mut status_buf = [0u8; 256];
        let mut last_pid_check = Instant::now() - Duration::from_secs(5);

        while Instant::now() < deadline {
            if hooked_pid.is_none() || last_pid_check.elapsed() >= Duration::from_millis(1000) {
                last_pid_check = Instant::now();
                let current_pids = find_wechat_pids();
                let current_main = current_pids.first().copied();

                if let Some(old) = hooked_pid {
                    if !current_pids.contains(&old) {
                        let _ = cleanup_hook();
                        hooked_pid = None;
                        on_progress("检测到微信进程重启，正在重新挂载新主进程...".to_string());
                        std::thread::sleep(Duration::from_millis(1200));
                        continue;
                    }
                }

                if hooked_pid.is_none() {
                    if let Some(pid) = current_main {
                        if init_hook(pid) {
                            hooked_pid = Some(pid);
                            let tip = format!(
                                "已挂载微信主进程 (PID {pid})！请现在点击微信窗口的【进入微信】登录（仅首次需要）"
                            );
                            logs.push(tip.clone());
                            on_progress(tip);
                        } else {
                            let err_ptr = get_last_err();
                            let err_msg = if !err_ptr.is_null() {
                                CStr::from_ptr(err_ptr).to_string_lossy().to_string()
                            } else {
                                "权限不足".to_string()
                            };
                            let _ = cleanup_hook();
                            return Ok(KeyExtractOutcome {
                                success: false,
                                key_saved: false,
                                pid: Some(pid),
                                message: format!("挂载微信主进程 (PID {pid}) 失败：{err_msg}（请右键 tracememo-native.exe 选择「以管理员身份运行」）"),
                                logs: vec![err_msg],
                            });
                        }
                    } else {
                        on_progress("等待打开微信客户端...".to_string());
                        std::thread::sleep(Duration::from_millis(400));
                        continue;
                    }
                }
            }

            key_buf.fill(0);
            if poll_key(key_buf.as_mut_ptr() as *mut c_char, key_buf.len() as c_int) {
                let nul = key_buf.iter().position(|&b| b == 0).unwrap_or(key_buf.len());
                let key = String::from_utf8_lossy(&key_buf[..nul]).trim().to_string();
                if key.len() == 64 && key.chars().all(|c| c.is_ascii_hexdigit()) {
                    let _ = cleanup_hook();
                    vault.save_key(account_root, &key)?;
                    on_progress("成功捕获 64 位数据库密钥并永久加密保存！".to_string());
                    return Ok(KeyExtractOutcome {
                        success: true,
                        key_saved: true,
                        pid: hooked_pid,
                        message: "数据库密钥捕获成功（已存入系统 DPAPI，后续启动自动直连）".to_string(),
                        logs,
                    });
                }
            }

            for _ in 0..4 {
                status_buf.fill(0);
                let mut level: c_int = 0;
                if !get_status(status_buf.as_mut_ptr() as *mut c_char, status_buf.len() as c_int, &mut level) {
                    break;
                }
                let nul = status_buf.iter().position(|&b| b == 0).unwrap_or(status_buf.len());
                let msg = String::from_utf8_lossy(&status_buf[..nul]).trim().to_string();
                if !msg.is_empty() {
                    on_progress(format!("Hook: {msg}"));
                    logs.push(msg);
                }
            }
            std::thread::sleep(Duration::from_millis(120));
        }

        if hooked_pid.is_some() {
            let _ = cleanup_hook();
        }
        Ok(KeyExtractOutcome {
            success: false,
            key_saved: false,
            pid: hooked_pid,
            message: "等待微信登录超时：若微信之前已登录，请点击「🔄 一键重启微信并捕获密钥」，然后在弹出的微信框点一次【进入微信】即可".to_string(),
            logs,
        })
    }
}

pub fn prepend_dll_search_dirs(resource_root: &Path, extra_dir: Option<&Path>) {
    let mut dirs_to_add = Vec::new();
    if let Some(d) = extra_dir {
        if d.is_dir() {
            dirs_to_add.push(d.to_path_buf());
        }
    }
    for sub in [
        resource_root.join("runtime").join("win32"),
        resource_root.join("wcdb").join("win32").join("x64"),
        resource_root.join("key").join("win32").join("x64"),
    ] {
        if sub.is_dir() {
            dirs_to_add.push(sub);
        }
    }
    if dirs_to_add.is_empty() {
        return;
    }
    let current = std::env::var_os("PATH").unwrap_or_default();
    let mut joined: Vec<PathBuf> = dirs_to_add;
    joined.extend(std::env::split_paths(&current));
    if let Ok(new_path) = std::env::join_paths(joined) {
        std::env::set_var("PATH", new_path);
    }
}
