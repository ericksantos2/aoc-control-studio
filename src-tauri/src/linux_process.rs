#![cfg(target_os = "linux")]

//! Detecção de aplicativos para a automação de perfis no Linux.
//!
//! - **Wayfire (Wayland):** consulta o socket IPC (`WAYFIRE_SOCKET`) via
//!   `window-rules/get-focused-view` e valida se a janela está visível no
//!   workspace atual. Isso detecta corretamente janelas Wayland nativas,
//!   janelas XWayland e workspaces vazios.
//! - **X11 / XWayland:** a janela em foco é obtida via `_NET_ACTIVE_WINDOW` e o
//!   processo via `_NET_WM_PID`. Isso cobre sessões X11 e jogos Steam/Proton/Wine.
//! - **Wayland nativo (outros compositores):** quando não há API de foco
//!   disponível, o chamador pode recorrer a [`running_process_names`].
//!
//! Para processos Wine/Proton o nome considerado é o do executável Windows
//! (ex.: `cs2.exe`), extraído de `argv[0]` (`C:\...\cs2.exe`).

use crate::ddc::RunningAppInfo;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{Read, Write};
use std::os::unix::fs::MetadataExt;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Duration;
use x11rb::connection::Connection;
use x11rb::protocol::xproto::{Atom, AtomEnum, ConnectionExt, Window};
use x11rb::rust_connection::RustConnection;

/// Resultado da consulta de foco ao compositor/WM no Linux.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FocusResult {
    /// Janela em foco identificada pelo nome do executável (ou `app-id`).
    App(String),
    /// Compositor respondeu que não há janela em foco (desktop / workspace vazio).
    Desktop,
    /// Nenhum método de consulta de foco disponível para o compositor atual.
    Unavailable,
}

/// Nomes do próprio aplicativo (ignorados pela automação)
pub const SELF_NAMES: &[&str] = &[
    "app", "aoc-control-studio", "aoc control studio", "webkitwebprocess", "webkitnetworkprocess",
    "xwayland",
];

/// Processos auxiliares do Wine/Proton que não são jogos
const WINE_IGNORE: &[&str] = &[
    "wineserver", "services.exe", "winedevice.exe", "plugplay.exe", "explorer.exe", "svchost.exe",
    "rpcss.exe", "conhost.exe", "start.exe", "tabtip.exe", "steam.exe", "rundll32.exe",
    "winemenubuilder.exe", "wineboot.exe", "cmd.exe", "steamwebhelper.exe", "crashpad_handler.exe",
];

/// Wrappers/processos auxiliares que ficam entre o gamescope e o executável real do jogo
const GAMESCOPE_IGNORE: &[&str] = &[
    "gamescope", "gamescope-wl", "gamescopereaper", "reaper", "steam-launch-wrapper",
    "steam-runtime-supervisor", "steam-runtime-launch-client", "_v2-entry-point",
    "srt-bwrap", "bwrap", "pv-adverb", "pressure-vessel", "mangoapp", "mangohud",
    "xwayland", "sh", "bash", "dash", "env", "wine", "wine64", "wine-preloader",
    "wine64-preloader", "proton", "python", "python3", "cs2.sh", "steam",
    "steamwebhelper", "gameoverlayui", "crashhandler",
];

/// Extrai o PPID de uma linha `/proc/<pid>/stat`.
fn parse_ppid_from_stat(stat: &str) -> Option<u32> {
    let close_paren = stat.rfind(')')?;
    let after = stat.get(close_paren + 2..)?;
    // Campos após ") ": state ppid ...
    let mut parts = after.split_whitespace();
    let _state = parts.next()?;
    parts.next()?.parse::<u32>().ok()
}

fn process_ppid(pid: u32) -> Option<u32> {
    let stat = fs::read_to_string(format!("/proc/{}/stat", pid)).ok()?;
    parse_ppid_from_stat(&stat)
}

fn is_ignored_gamescope_child(name: &str) -> bool {
    let lower = name.trim().to_lowercase();
    let norm = normalize(&lower);
    lower.is_empty()
        || lower.ends_with(".sh")
        || SELF_NAMES.contains(&lower.as_str())
        || WINE_IGNORE.contains(&lower.as_str())
        || GAMESCOPE_IGNORE.contains(&lower.as_str())
        || GAMESCOPE_IGNORE.contains(&norm.as_str())
        || lower.starts_with("srt-")
        || lower.starts_with("pv-")
        || lower.starts_with("steam-runtime")
        || lower.starts_with("pressure-vessel")
}

/// Quando a janela em foco é `gamescope`, percorre a árvore de processos filhos
/// em `/proc` para encontrar o executável real do jogo (ex.: `cs2`, `cs2.exe`).
fn resolve_gamescope_game(gamescope_pid: u32) -> Option<String> {
    let mut children_map: HashMap<u32, Vec<u32>> = HashMap::new();
    for pid in user_pids() {
        if let Some(ppid) = process_ppid(pid) {
            children_map.entry(ppid).or_default().push(pid);
        }
    }

    // BFS a partir do PID do gamescope guardando profundidade (o jogo real fica nas folhas)
    let mut queue: std::collections::VecDeque<(u32, usize)> = std::collections::VecDeque::new();
    let mut visited: HashSet<u32> = HashSet::new();
    queue.push_back((gamescope_pid, 0));
    visited.insert(gamescope_pid);

    let mut best_exe: Option<(usize, String)> = None;
    let mut best_native: Option<(usize, String)> = None;

    while let Some((pid, depth)) = queue.pop_front() {
        if depth > 0 {
            if let Some(name) = process_name(pid) {
                if !is_ignored_gamescope_child(&name) {
                    if name.ends_with(".exe") {
                        if best_exe.as_ref().map_or(true, |(d, _)| depth >= *d) {
                            best_exe = Some((depth, name));
                        }
                    } else if best_native.as_ref().map_or(true, |(d, _)| depth >= *d) {
                        best_native = Some((depth, name));
                    }
                }
            }
        }

        if let Some(kids) = children_map.get(&pid) {
            for &kid in kids {
                if visited.insert(kid) {
                    queue.push_back((kid, depth + 1));
                }
            }
        }
    }

    best_exe.or(best_native).map(|(_, name)| name)
}

/// Resolve o nome do executável de um PID, descendo para o processo do jogo caso seja `gamescope`.
fn resolve_focus_exe_for_pid(pid: u32) -> Option<String> {
    let exe = process_name(pid)?;
    if normalize(&exe) == "gamescope" || exe.starts_with("gamescope") {
        if let Some(game) = resolve_gamescope_game(pid) {
            return Some(game);
        }
    }
    Some(exe)
}

/// Normaliza um nome de executável para comparação (minúsculas, sem `.exe`).
pub fn normalize(name: &str) -> String {
    let lower = name.trim().to_lowercase();
    lower.strip_suffix(".exe").map(str::to_string).unwrap_or(lower)
}

// ---------------------------------------------------------------------------
// /proc
// ---------------------------------------------------------------------------

fn basename(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

/// Extrai o nome do executável a partir de `argv[0]`, preservando caminhos com
/// espaços (ex.: `/mnt/Windows/Program Files (x86)/.../cs2`) e ainda lidando com
/// Electron/Chromium quando reescrevem `argv[0]` como uma string com flags.
fn extract_exe_name(argv0: &str, comm: Option<&str>) -> Option<String> {
    let trimmed = argv0.trim();
    if trimmed.is_empty() {
        return comm.map(|s| s.trim().to_lowercase()).filter(|s| !s.is_empty());
    }

    let mut candidate = trimmed;
    if candidate.starts_with('/') && candidate.contains(' ') {
        let full_base = basename(candidate).to_lowercase();
        let path_exists = std::path::Path::new(candidate).exists();
        let looks_like_rewritten_cmdline =
            candidate.contains(" -") || full_base.contains(' ');
        // Só corta no primeiro espaço se NÃO for um arquivo real e parecer cmdline reescrita
        // (ex.: "/opt/discord/Discord --type=renderer"), nunca para caminhos tipo
        // "/mnt/Windows/Program Files (x86)/.../cs2".
        if !path_exists && looks_like_rewritten_cmdline {
            // Para Electron/Chromium o nome antes do espaço (ex.: "discord") costuma bater
            // com /proc/<pid>/comm ou o segmento final tem espaço/flags.
            if let Some((first, _)) = candidate.split_once(' ') {
                let first_base = basename(first).to_lowercase();
                let comm_lower = comm.map(|s| s.trim().to_lowercase());
                if full_base.contains(' ')
                    || candidate.contains(" --")
                    || comm_lower.as_deref() == Some(first_base.as_str())
                {
                    candidate = first;
                }
            }
        }
    }

    let name = basename(candidate).trim().to_lowercase();
    if !name.is_empty() {
        return Some(name);
    }
    comm.map(|s| s.trim().to_lowercase()).filter(|s| !s.is_empty())
}

/// Nome principal de um processo (minúsculas).
fn process_name(pid: u32) -> Option<String> {
    let comm = process_comm(pid);
    if let Ok(cmdline) = fs::read(format!("/proc/{}/cmdline", pid)) {
        let argv0_raw = cmdline.split(|&b| b == 0).next().unwrap_or_default();
        let argv0 = String::from_utf8_lossy(argv0_raw);
        if let Some(name) = extract_exe_name(&argv0, comm.as_deref()) {
            return Some(name);
        }
    }
    // Fallback: comm (limitado a 15 caracteres)
    comm
}

fn process_comm(pid: u32) -> Option<String> {
    fs::read_to_string(format!("/proc/{}/comm", pid))
        .ok()
        .map(|s| s.trim().to_lowercase())
        .filter(|s| !s.is_empty())
}

/// PIDs de processos do usuário atual.
fn user_pids() -> Vec<u32> {
    let uid = unsafe { libc::getuid() };
    let Ok(rd) = fs::read_dir("/proc") else {
        return Vec::new();
    };
    rd.flatten()
        .filter_map(|e| {
            let pid: u32 = e.file_name().to_str()?.parse().ok()?;
            let meta = e.metadata().ok()?;
            (meta.uid() == uid).then_some(pid)
        })
        .collect()
}

/// Conjunto (normalizado) dos nomes de todos os processos do usuário em execução.
pub fn running_process_names() -> HashSet<String> {
    let mut set = HashSet::new();
    for pid in user_pids() {
        if let Some(n) = process_name(pid) {
            set.insert(normalize(&n));
        }
        if let Some(c) = process_comm(pid) {
            set.insert(normalize(&c));
        }
    }
    set
}

// ---------------------------------------------------------------------------
// X11 / XWayland
// ---------------------------------------------------------------------------

struct X11 {
    conn: RustConnection,
    root: Window,
    net_active_window: Atom,
    net_client_list: Atom,
    net_wm_pid: Atom,
    net_wm_name: Atom,
    utf8_string: Atom,
}

impl X11 {
    fn connect() -> Option<Self> {
        std::env::var_os("DISPLAY")?;
        let (conn, screen_num) = x11rb::connect(None).ok()?;
        let root = conn.setup().roots.get(screen_num)?.root;
        let atom = |name: &str| -> Option<Atom> {
            Some(conn.intern_atom(false, name.as_bytes()).ok()?.reply().ok()?.atom)
        };
        Some(Self {
            net_active_window: atom("_NET_ACTIVE_WINDOW")?,
            net_client_list: atom("_NET_CLIENT_LIST")?,
            net_wm_pid: atom("_NET_WM_PID")?,
            net_wm_name: atom("_NET_WM_NAME")?,
            utf8_string: atom("UTF8_STRING")?,
            conn,
            root,
        })
    }

    fn get_u32s(&self, win: Window, prop: Atom, ty: AtomEnum) -> Result<Vec<u32>, ()> {
        let reply = self
            .conn
            .get_property(false, win, prop, ty, 0, 4096)
            .map_err(|_| ())?
            .reply()
            .map_err(|_| ())?;
        Ok(reply.value32().map(|it| it.collect()).unwrap_or_default())
    }

    fn window_pid(&self, win: Window) -> Option<u32> {
        self.get_u32s(win, self.net_wm_pid, AtomEnum::CARDINAL)
            .ok()?
            .first()
            .copied()
            .filter(|&p| p != 0)
    }

    fn window_title(&self, win: Window) -> String {
        let fetch = |prop: Atom, ty: Atom| -> Option<String> {
            let r = self.conn.get_property(false, win, prop, ty, 0, 1024).ok()?.reply().ok()?;
            let s = String::from_utf8_lossy(&r.value).trim().to_string();
            (!s.is_empty()).then_some(s)
        };
        fetch(self.net_wm_name, self.utf8_string)
            .or_else(|| fetch(AtomEnum::WM_NAME.into(), AtomEnum::STRING.into()))
            .unwrap_or_default()
    }
}

static X11_CONN: Mutex<Option<X11>> = Mutex::new(None);

/// Executa `f` com a conexão X11 (reconectando se necessário).
fn with_x11<R>(f: impl Fn(&X11) -> Result<R, ()>) -> Option<R> {
    let mut guard = X11_CONN.lock().ok()?;
    for _ in 0..2 {
        if guard.is_none() {
            *guard = X11::connect();
        }
        let x = guard.as_ref()?;
        match f(x) {
            Ok(r) => return Some(r),
            Err(()) => *guard = None, // Conexão caiu: tenta reconectar uma vez
        }
    }
    None
}

// ---------------------------------------------------------------------------
// Wayfire IPC (Wayland)
// ---------------------------------------------------------------------------

fn find_wayfire_socket() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("WAYFIRE_SOCKET") {
        let p = PathBuf::from(path);
        if !p.as_os_str().is_empty() && p.exists() {
            return Some(p);
        }
    }

    let runtime_dir = PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR")?);
    if let Some(wl) = std::env::var_os("WAYLAND_DISPLAY") {
        let candidate = runtime_dir.join(format!("wayfire-{}-.socket", wl.to_string_lossy()));
        if candidate.exists() {
            return Some(candidate);
        }
    }

    let rd = fs::read_dir(&runtime_dir).ok()?;
    for entry in rd.flatten() {
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if name_str.starts_with("wayfire-") && name_str.ends_with(".socket") {
            return Some(entry.path());
        }
    }
    None
}

fn wayfire_ipc_request(stream: &mut UnixStream, method: &str) -> Option<serde_json::Value> {
    let payload = serde_json::json!({ "method": method }).to_string();
    let payload_bytes = payload.as_bytes();
    let len_bytes = (payload_bytes.len() as u32).to_le_bytes();
    stream.write_all(&len_bytes).ok()?;
    stream.write_all(payload_bytes).ok()?;
    stream.flush().ok()?;

    let mut header = [0u8; 4];
    stream.read_exact(&mut header).ok()?;
    let resp_len = u32::from_le_bytes(header) as usize;
    if resp_len == 0 || resp_len > 4 * 1024 * 1024 {
        return None;
    }

    let mut buf = vec![0u8; resp_len];
    stream.read_exact(&mut buf).ok()?;
    serde_json::from_slice(&buf).ok()
}

fn wayfire_view_on_current_workspace(stream: &mut UnixStream, info: &serde_json::Value) -> bool {
    let Some(geom) = info.get("geometry") else {
        return true;
    };
    let (Some(vx), Some(vy), Some(vw), Some(vh)) = (
        geom.get("x").and_then(|v| v.as_f64()),
        geom.get("y").and_then(|v| v.as_f64()),
        geom.get("width").and_then(|v| v.as_f64()),
        geom.get("height").and_then(|v| v.as_f64()),
    ) else {
        return true;
    };
    let Some(output_id) = info.get("output-id").and_then(|v| v.as_i64()) else {
        return true;
    };

    let Some(outputs) = wayfire_ipc_request(stream, "window-rules/list-outputs") else {
        return true;
    };
    let Some(outputs_arr) = outputs.as_array() else {
        return true;
    };
    let Some(output) = outputs_arr
        .iter()
        .find(|o| o.get("id").and_then(|v| v.as_i64()) == Some(output_id))
    else {
        return true;
    };
    let Some(out_geom) = output.get("geometry") else {
        return true;
    };
    let (Some(ow), Some(oh)) = (
        out_geom.get("width").and_then(|v| v.as_f64()),
        out_geom.get("height").and_then(|v| v.as_f64()),
    ) else {
        return true;
    };

    // No Wayfire, a geometria da view é relativa ao workspace atual do output:
    // views fora de [0, ow) x [0, oh) pertencem a outro workspace.
    vx + vw > 0.0 && vx < ow && vy + vh > 0.0 && vy < oh
}

fn wayfire_focused_view() -> Option<FocusResult> {
    let sock_path = find_wayfire_socket()?;
    let mut stream = UnixStream::connect(sock_path).ok()?;
    let timeout = Some(Duration::from_millis(250));
    let _ = stream.set_read_timeout(timeout);
    let _ = stream.set_write_timeout(timeout);

    let resp = wayfire_ipc_request(&mut stream, "window-rules/get-focused-view")?;
    if resp.get("result").and_then(|v| v.as_str()) != Some("ok") {
        return None;
    }

    let Some(info) = resp.get("info").filter(|v| v.is_object()) else {
        return Some(FocusResult::Desktop);
    };

    let mapped = info.get("mapped").and_then(|v| v.as_bool()).unwrap_or(false);
    let minimized = info.get("minimized").and_then(|v| v.as_bool()).unwrap_or(false);
    if !mapped || minimized {
        return Some(FocusResult::Desktop);
    }

    if !wayfire_view_on_current_workspace(&mut stream, info) {
        return Some(FocusResult::Desktop);
    }

    if let Some(pid) = info.get("pid").and_then(|v| v.as_i64()).filter(|&p| p > 0) {
        if let Some(exe) = resolve_focus_exe_for_pid(pid as u32) {
            return Some(FocusResult::App(exe));
        }
    }

    if let Some(app_id) = info
        .get("app-id")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != "nil")
    {
        return Some(FocusResult::App(app_id.to_lowercase()));
    }

    Some(FocusResult::Desktop)
}

/// Nome do executável da janela X11/XWayland em foco. Retorna `None` quando o foco
/// está em uma janela Wayland nativa (ou não há servidor X disponível).
pub fn get_foreground_exe_name() -> Option<String> {
    with_x11(|x| {
        let active = x
            .get_u32s(x.root, x.net_active_window, AtomEnum::WINDOW)?
            .first()
            .copied()
            .unwrap_or(0);
        if active == 0 {
            return Ok(None);
        }
        Ok(x.window_pid(active).and_then(resolve_focus_exe_for_pid))
    })
    .flatten()
}

/// Consulta a janela atualmente em foco no Linux.
///
/// Prioriza o IPC do Wayfire quando disponível (suporta Wayland nativo, XWayland
/// e troca de workspaces). Caso contrário, usa X11/XWayland (`_NET_ACTIVE_WINDOW`).
pub fn get_foreground_focus() -> FocusResult {
    if let Some(result) = wayfire_focused_view() {
        return result;
    }

    match get_foreground_exe_name() {
        Some(exe) => FocusResult::App(exe),
        None => FocusResult::Unavailable,
    }
}

// ---------------------------------------------------------------------------
// Lista de aplicativos abertos
// ---------------------------------------------------------------------------

/// Mapa "nome do executável" → "nome amigável" a partir dos arquivos .desktop.
fn desktop_entries() -> HashMap<String, String> {
    let mut dirs: Vec<std::path::PathBuf> = vec![
        "/usr/share/applications".into(),
        "/usr/local/share/applications".into(),
        "/var/lib/flatpak/exports/share/applications".into(),
    ];
    if let Some(home) = std::env::var_os("HOME") {
        let home = std::path::PathBuf::from(home);
        dirs.push(home.join(".local/share/applications"));
        dirs.push(home.join(".local/share/flatpak/exports/share/applications"));
    }

    let mut map = HashMap::new();
    for dir in dirs {
        let Ok(rd) = fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            let path = e.path();
            if path.extension().and_then(|s| s.to_str()) != Some("desktop") {
                continue;
            }
            let Ok(text) = fs::read_to_string(&path) else { continue };
            let mut name = None;
            let mut exec = None;
            let mut hidden = false;
            let mut in_main = false;
            for line in text.lines() {
                let line = line.trim();
                if line.starts_with('[') {
                    in_main = line == "[Desktop Entry]";
                    continue;
                }
                if !in_main {
                    continue;
                }
                if let Some(v) = line.strip_prefix("Name=") {
                    name.get_or_insert_with(|| v.to_string());
                } else if let Some(v) = line.strip_prefix("Exec=") {
                    exec.get_or_insert_with(|| v.to_string());
                } else if matches!(line, "NoDisplay=true" | "Hidden=true" | "Terminal=true")
                    || (line.starts_with("Type=") && line != "Type=Application")
                {
                    // Ignora serviços, applets de painel e utilitários de terminal
                    hidden = true;
                }
            }
            if hidden {
                continue;
            }
            if let (Some(name), Some(exec)) = (name, exec) {
                // Ignora wrappers (env, flatpak run, sh -c...) e pega o primeiro binário real
                let bin = exec
                    .split_whitespace()
                    .find(|t| !t.contains('=') && *t != "env")
                    .map(|t| basename(t.trim_matches('"')).to_lowercase());
                if let Some(bin) = bin {
                    if !bin.is_empty() && bin != "flatpak" && bin != "sh" && bin != "bash" {
                        map.entry(bin).or_insert(name);
                    }
                }
            }
        }
    }
    map
}

pub fn list_running_apps() -> Vec<RunningAppInfo> {
    let mut apps: Vec<RunningAppInfo> = Vec::new();
    let push = |apps: &mut Vec<RunningAppInfo>, name: String, exe: String| {
        if exe.is_empty() || SELF_NAMES.contains(&exe.as_str()) || WINE_IGNORE.contains(&exe.as_str()) {
            return;
        }
        if !apps.iter().any(|a| a.exe_name == exe) {
            apps.push(RunningAppInfo { name, exe_name: exe });
        }
    };

    // 1. Janelas X11/XWayland abertas (jogos Wine/Proton, Steam etc.)
    if let Some(windows) = with_x11(|x| {
        let list = x.get_u32s(x.root, x.net_client_list, AtomEnum::WINDOW)?;
        Ok(list
            .into_iter()
            .filter_map(|w| {
                let pid = x.window_pid(w)?;
                let exe = process_name(pid)?;
                let title = x.window_title(w);
                Some((if title.is_empty() { exe.clone() } else { title }, exe))
            })
            .collect::<Vec<_>>())
    }) {
        for (title, exe) in windows {
            push(&mut apps, title, exe);
        }
    }

    // 2. Processos do usuário: executáveis Windows (.exe) e apps com atalho .desktop
    let desktop = desktop_entries();
    for pid in user_pids() {
        let Some(name) = process_name(pid) else { continue };
        if name.ends_with(".exe") {
            push(&mut apps, name.clone(), name);
            continue;
        }
        let comm = process_comm(pid).unwrap_or_default();
        // comm é truncado em 15 caracteres: só serve de fallback quando completo
        let comm_match = if comm.len() < 15 { desktop.get(&comm) } else { None };
        if let Some(friendly) = desktop.get(&name).or(comm_match) {
            push(&mut apps, friendly.clone(), name);
        }
    }

    apps.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    apps
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_extract_exe_name_paths_with_spaces() {
        assert_eq!(
            extract_exe_name(
                "/mnt/Windows/Program Files (x86)/Steam/steamapps/common/Counter-Strike Global Offensive/game/bin/linuxsteamrt64/cs2",
                Some("cs2")
            ),
            Some("cs2".to_string())
        );
        // Mesmo em caminho dentro de container (que não existe no host)
        assert_eq!(
            extract_exe_name(
                "/fake/Program Files (x86)/My Game/bin/mygame",
                Some("mygame")
            ),
            Some("mygame".to_string())
        );
        // Electron/Chromium com argv[0] reescrito contendo flags
        assert_eq!(
            extract_exe_name(
                "/opt/discord/Discord --type=renderer --enable-features=Foo",
                Some("discord")
            ),
            Some("discord".to_string())
        );
        // Wine/Proton
        assert_eq!(
            extract_exe_name(
                "C:\\Program Files (x86)\\Steam\\cs2.exe",
                Some("cs2.exe")
            ),
            Some("cs2.exe".to_string())
        );
    }

    #[test]
    fn test_parse_ppid_from_stat() {
        assert_eq!(parse_ppid_from_stat("1234 (cs2) S 1000 1000 1000"), Some(1000));
        assert_eq!(parse_ppid_from_stat("55 (my (weird) proc) R 42 42 42"), Some(42));
        assert!(is_ignored_gamescope_child("srt-bwrap"));
        assert!(is_ignored_gamescope_child("mangoapp"));
        assert!(is_ignored_gamescope_child("cs2.sh"));
        assert!(!is_ignored_gamescope_child("cs2"));
        assert!(!is_ignored_gamescope_child("cs2.exe"));
    }

    #[test]
    fn test_wayfire_live_focus_when_socket_present() {
        if find_wayfire_socket().is_none() {
            return;
        }
        let res = wayfire_focused_view();
        assert!(res.is_some(), "Wayfire IPC deve responder quando o socket existe");
        println!("Wayfire focus result: {:?}", res);
    }
}
