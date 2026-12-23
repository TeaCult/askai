# Installation

All platforms compile from the committed `Cargo.lock` using Rust stable and the native linker. Install and sign in to the provider CLIs you intend to use.

### Linux

**Prerequisites:** Rust toolchain (`rustup`), C linker (`gcc`/`clang`), and optionally `flameshot` (for `--shot`) and `tmux` (for `--term`).

```bash
# 1. Install Rust if needed
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y
source "$HOME/.cargo/env"

# 2. Optional tools for screenshots & tmux capture (Debian/Ubuntu example)
sudo apt-get install -y flameshot tmux

# 3. Clone, test, build, and install to ~/.local/bin
git clone https://github.com/TeaCult/askai.git
cd askai
cargo test --locked --test e2e
cargo build --locked --release
mkdir -p "$HOME/.local/bin"
ln -sf "$PWD/target/release/askai" "$HOME/.local/bin/askai"

# 4. Ensure ~/.local/bin is on PATH (~/.bashrc or ~/.zshrc)
echo 'export PATH="$HOME/.local/bin:$PATH"' >> ~/.bashrc
source ~/.bashrc

askai --show-config
```

### macOS

**Prerequisites:** Xcode Command Line Tools (`xcode-select --install`) and Rust (`rustup`). No third-party screenshot app is needed (`--shot` uses built-in `screencapture -i`).

```zsh
# 1. Install Xcode Command Line Tools & Rust if needed
xcode-select --install
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y
source "$HOME/.cargo/env"

# 2. Clone, test, build, and install to ~/.local/bin
git clone https://github.com/TeaCult/askai.git
cd askai
cargo test --locked --test e2e
cargo build --locked --release
mkdir -p "$HOME/.local/bin"
ln -sf "$PWD/target/release/askai" "$HOME/.local/bin/askai"

# 3. Add ~/.local/bin to PATH (~/.zshrc)
echo 'export PATH="$HOME/.local/bin:$PATH"' >> ~/.zshrc
source ~/.zshrc

askai --show-config
```

> **macOS `--shot` permission note:** To capture application windows (not just the menu bar and wallpaper), grant your terminal app permission once in **System Settings -> Privacy & Security -> Screen & System Audio Recording**, then reopen Terminal.

### Windows

**Prerequisites:** Visual Studio 2022 Build Tools (C++ MSVC workload) and Rust (`rustup-init.exe`). No third-party screenshot app is needed (`--shot` uses Windows' built-in Snipping Tool).

Run in **Command Prompt (`cmd.exe`)** with MSVC initialized:

```bat
:: 1. Initialize MSVC environment (adjust path if VS Build Tools is installed elsewhere)
call "C:\BuildTools\VS2022\VC\Auxiliary\Build\vcvars64.bat"

:: 2. Clone, test, and build release binary
git clone https://github.com/TeaCult/askai.git C:\builds\askai
cd /d C:\builds\askai
cargo test --locked --test e2e
cargo build --locked --release
```

Install `askai.exe` to `%USERPROFILE%\.local\bin` and add it to your persistent User `Path` (works in both **PowerShell** and **CMD** after opening a new terminal):

```powershell
$binDir = Join-Path $env:USERPROFILE ".local\bin"
New-Item -ItemType Directory -Force -Path $binDir | Out-Null
Copy-Item -Force "C:\builds\askai\target\release\askai.exe" (Join-Path $binDir "askai.exe")

$cur = [Environment]::GetEnvironmentVariable("Path", "User")
$parts = @($cur -split ";" | Where-Object { $_.Trim() -ne "" })
if ($parts -notcontains $binDir) {
    [Environment]::SetEnvironmentVariable("Path", (($parts + $binDir) -join ";"), "User")
}
```

Open a **new** PowerShell or Command Prompt window and verify:

```powershell
askai --show-config
```

---

[Back to README](../README.md)
