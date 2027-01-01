# 🖥️ AOC Control Studio

<p align="center">
  <strong>English</strong> | <a href="README.pt-BR.md">Português (BR)</a>
</p>

<p align="center">
  <strong>A modern, lightweight, ultra-fast desktop app for native hardware control, picture modes, and automatic profile switching on AOC gaming monitors (such as the AOC 24G2S / 24G2).</strong>
</p>

<p align="center">
  <img src="https://img.shields.io/badge/Tauri-v2-blue?logo=tauri&logoColor=white" alt="Tauri v2" />
  <img src="https://img.shields.io/badge/Rust-Edition%202024-orange?logo=rust&logoColor=white" alt="Rust" />
  <img src="https://img.shields.io/badge/React-19-61DAFB?logo=react&logoColor=black" alt="React 19" />
  <img src="https://img.shields.io/badge/TypeScript-5.8-blue?logo=typescript&logoColor=white" alt="TypeScript" />
  <img src="https://img.shields.io/badge/TailwindCSS-v4-38B2AC?logo=tailwind-css&logoColor=white" alt="Tailwind CSS" />
  <img src="https://img.shields.io/badge/Platform-Windows-0078D6?logo=windows&logoColor=white" alt="Windows" />
  <img src="https://img.shields.io/badge/Platform-Linux-FCC624?logo=linux&logoColor=black" alt="Linux" />
</p>

---

## 📖 Overview

**AOC Control Studio** replaces bloated, unstable manufacturer utilities with a modern, native, low-overhead solution. By communicating directly over **DDC/CI** (I2C protocol from the GPU to the monitor) and native OS APIs, it sends commands straight to the monitor's microcontroller without touching the physical buttons.

Beyond manual image tuning, the app features **smart per-app automatic profile switching**: launch a game and your monitor instantly applies your gaming picture settings and overdrive; switch back to the desktop or another workspace and it restores your default profile automatically.

---

## ✨ Key Features

### 🎮 Built-in & Custom Picture Modes
- **Competitive FPS:** Maximum visibility with Strong Overdrive, calibrated Shadow Control, and center crosshair (Dial Point).
- **RTS / MOBA:** Boosted colors (Game Color), balanced response time, and Adaptive-Sync enabled.
- **Racing / Immersion:** Vivid color saturation and tear-free fluidity.
- **Work / Reading:** Reduced brightness and Low Blue Light filtering to prevent eye strain.
- **Cinema / Video:** Gamma 3 and warm color temperature with dynamic contrast.
- **Unlimited Custom Modes:** Create, edit, and name profiles however you like.

### ⚡ Smart Per-App Automation
- **Real-Time Auto-Switching:** Detects the focused window and applies the matching profile within milliseconds.
- **Automatic Desktop Fallback:** Pick a default profile and the app restores it whenever you close a game or switch to an empty workspace.
- **Per-Profile Toggle:** Enable or pause auto-switching for each profile directly from the home card without removing linked executables.
- **Elevated / Anti-Cheat Game Support (Windows):** Uses kernel process snapshots (`Toolhelp32Snapshot`) and `SeDebugPrivilege` so even games running as Administrator or protected by anti-cheats (Vanguard, BattlEye, EAC) are detected properly.

### 🛡️ Hardware Lock Protections Faithful to AOC Firmware
AOC monitors enforce internal rules that override or reset settings when conflicting commands are sent. AOC Control Studio respects and warns you about all of them:
- **AOC Game Mode:** Enabling FPS, RTS, Racing, or Gamer 1–3 locks Brightness, Contrast, Gamma, ECO Mode, DCR, Shadow Control, Overdrive, Game Color, and HDR Mode.
- **HDR Mode:** Built-in HDR profiles take over panel calibration, locking Gamma, ECO Mode, Contrast, Game Mode, Shadow Control, Game Color, and Low Blue Light.
- **ECO Mode:** Power-saving profiles lock Brightness and Contrast.

### 🪟 Modern Native UI
- **Custom Title Bar:** Clean, frameless window with smooth native dragging.
- **System Tray Integration:** Stays active in the tray when you close the window (`X`), keeping automation running in the background.
- **Multi-language Support:** English and Brazilian Portuguese via `react-i18next`.

---

## 🛠️ Tech Stack

- **Core & Backend:** [Rust](https://www.rust-lang.org/) with [Tauri v2](https://v2.tauri.app/) (System Tray, ACL, and high-performance IPC).
- **Frontend:** [React 19](https://react.dev/), [TypeScript](https://www.typescriptlang.org/), [TanStack Router](https://tanstack.com/router), [Tailwind CSS v4](https://tailwindcss.com/), and [Lucide Icons](https://lucide.dev/).
- **Hardware Communication:** Win32 API (`dxva2.dll`, `user32.dll`, `kernel32.dll`, `advapi32.dll`) and Linux I2C DDC/CI VCP (`/dev/i2c-*`).

---

## 📦 Building from Source (Windows)

> [!NOTE]
> Run commands in PowerShell from the **project root**.
> The included `.\build.ps1` script automatically handles paths with spaces on Windows and writes final packages to `.\Distribuicao`.

### Install Dependencies
```powershell
pnpm install
```

### Run in Development Mode
```powershell
pnpm tauri dev
```

### Build Portable Version (`.zip`)
Compiles the release executable and bundles it with `WebView2Loader.dll` into `.\Distribuicao\AOC-Control-Studio-Portable.zip`:
```powershell
.\build.ps1 -Type portable
```

### Build Setup Installer (`.exe` via NSIS)
```powershell
.\build.ps1 -Type nsis
```
*Output: `.\Distribuicao\AOC-Control-Studio-Setup.exe`.*

### Build Windows Installer Package (`.msi`)
```powershell
.\build.ps1 -Type msi
```
*Output: `.\Distribuicao\AOC-Control-Studio.msi`.*

### Build All Windows Formats at Once
```powershell
.\build.ps1 -Type all
```

---

## 🐧 Linux (Wayland / X11)

Reference environment: **Pop!_OS 24.04 (COSMIC, Wayland)** and **Wayfire** with AOC 24G2 over DisplayPort. The Linux backend talks DDC/CI directly to the monitor via `/dev/i2c-*` (`i2c-dev`), automatically identifying the correct bus from DRM connectors (`/sys/class/drm/cardN-DP-X`) and EDID.

### 1. One-Time System Setup
```bash
sudo ./scripts/setup-linux.sh            # build dependencies (WebKitGTK, etc.) + I2C access
sudo ./scripts/setup-linux.sh --no-deps  # I2C access only (for end users)
```
This loads `i2c-dev` (now and at boot) and installs a udev rule (`uaccess`) granting the logged-in user access to **GPU** I2C buses without running the app as root. The `.deb` and `.rpm` packages install this rule automatically.

### 2. Development & Build
```bash
pnpm install
pnpm tauri dev           # development mode
./build.sh               # portable tarball + .deb + .AppImage + .rpm in ./Distribuicao
./build.sh deb           # or: portable | appimage | rpm
```

### Differences from Windows
| Feature | Linux |
| --- | --- |
| DDC/CI & TPV (F8 E1) controls | ✅ Identical to Windows (direct I2C) |
| Per-app automation | Active window via **Wayfire IPC** (`WAYFIRE_SOCKET`) or X11/XWayland (Steam/Proton/Wine games). On other Wayland compositors without a focus API, falls back to checking **running** linked executables |
| Executable names | `cs2.exe` (Proton) and `cs2` (native) are treated as equivalent (`.exe` is ignored) |
| FreeSync / VRR | Handled via compositor: `cosmic-randr` (COSMIC) or `kscreen-doctor` (KDE) |
| System HDR | Controlled by the compositor; monitor HDR profiles (Picture/Movie/Game) work normally |
| Logs | `~/.local/state/aoc-control-studio/aoc_debug.log` |

---

## 💡 Verbose / Debug Mode

Run with detailed DDC/CI, process detection, and hardware call logs:
```powershell
.\AOC-Control-Studio.exe -v
```
*(An `aoc_debug.log` file is also written automatically.)*

---

## 🤝 Credits & Acknowledgments

- **[reverse-engineer-anything (REA)](https://github.com/morluto/rea):** Special thanks to the reverse-engineering tools and methodology that made it possible to recover the proprietary hardware opcodes (TPV VCP `0xF8 / 0xE1` tables, `Game Color` saturation, `Shadow Control`, `Gamma` curves, and `HDR Mode` profiles).
- **Tauri & Rust community:** For providing a fast, modern, ultra-low-memory desktop framework.

---

## 📄 License

Distributed under the [MIT](LICENSE) license.
